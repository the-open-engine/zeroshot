use crate::source_code_provider::TestReviewCheckpoint;
use super::*;

#[path = "expected_check_tests.rs"]
mod expected_check_tests;
#[path = "head_transition_tests.rs"]
mod head_transition_tests;
#[path = "http_effect_tests.rs"]
mod http_effect_tests;
#[path = "pagination_tests.rs"]
mod pagination_tests;
#[path = "recovery_tests.rs"]
mod recovery_tests;

pub(super) fn enqueue_response() -> Value {
    json!({"data":{"enqueuePullRequest":{"mergeQueueEntry":{
        "id":"QUEUE_17","enqueuedAt":"2026-11-09T01:00:00Z","pullRequest":{
            "id":"PR_node_17","number":17,"repository":{"nameWithOwner":"acme/project"},
            "baseRefName":"main","headRefName":"zeroshot/v2-run","headRefOid":review().head_revision
        }
    }}}})
}

pub(super) fn direct_merge_response(merge_revision: &str) -> Value {
    let mut queued = enqueue_response();
    let mut pull = queued["data"]["enqueuePullRequest"]["mergeQueueEntry"]["pullRequest"].take();
    pull["merged"] = json!(true);
    pull["mergeCommit"] = json!({"oid": merge_revision});
    json!({"data":{"mergePullRequest":{"pullRequest":pull}}})
}

fn queued(in_queue: bool, auto: bool) -> Value {
    let mut page = policy_page_with_merge_capabilities(false, false, false);
    let pull = &mut page["data"]["repository"]["pullRequest"];
    pull["isMergeQueueEnabled"] = json!(true);
    pull["isInMergeQueue"] = json!(in_queue);
    pull["autoMergeRequest"] = if auto {
        json!({"enabledAt":"2026-10-15T00:00:00Z"})
    } else {
        Value::Null
    };
    pull["baseRef"]["rules"] = Value::Null;
    page
}

pub(super) fn queue_authority(
    root: &std::path::Path,
    states: &[Value],
    actions: &[(&str, &str)],
) -> GhCliDeliveryAuthority {
    assert!(!states.is_empty());
    let mut outcome = removed_queue_candidate("2026-11-09T00:00:00Z", "merged", vec![]);
    outcome["data"]["repository"]["pullRequest"]["timelineItems"]["nodes"] = json!([]);
    std::fs::write(
        root.join("queue-outcome.json"),
        json!([outcome]).to_string(),
    )
    .assert_value();
    for (index, state) in states.iter().enumerate() {
        std::fs::write(
            root.join(format!("policy-{index}.json")),
            if state.is_array() {
                state.clone()
            } else {
                json!([state])
            }
            .to_string(),
        )
        .assert_value();
    }
    let branches = actions
        .iter()
        .map(|(operation, action)| {
            format!("*'{operation}'*) printf '%s\n' \"$@\" >> \"$HOME/mutations\"; {action} ;;")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let program = root.join("gh-queue-fixture");
    write_executable(
        &program,
        format!(
            r#"#!/bin/sh
set -eu
case "$2" in
'repos/acme/project/rules/branches/main?per_page=100')
    printf '%s\n' "$@" >> "$HOME/rules-reads"
    if [ -f "$HOME/branch-rules-error" ]; then
        if [ -f "$HOME/branch-rules.json" ]; then /bin/cat "$HOME/branch-rules.json"; fi
        /bin/cat "$HOME/branch-rules-error" >&2; exit 1
    fi
    if [ -f "$HOME/branch-rules.json" ]; then /bin/cat "$HOME/branch-rules.json"; else printf '[[]]\n'; fi ;;
repos/acme/project/actions/jobs/*/logs) /bin/cat "$HOME/job-log" ;;
graphql)
case "$*" in
*'query QueueOutcome('*) /bin/cat "$HOME/queue-outcome.json" ;;
{branches}
*'query($owner:'*)
    index=0
    if [ -f "$HOME/reads" ]; then index=$(/bin/cat "$HOME/reads"); fi
    printf '%s' "$((index + 1))" > "$HOME/reads"
    if [ "$index" -gt 0 ] && [ -f "$HOME/require-completion" ]; then [ -f "$HOME/completed" ] || exit 31; fi
    if [ "$index" -gt {last} ]; then index={last}; fi
    if [ -f "$HOME/policy-$index.stderr" ]; then /bin/cat "$HOME/policy-$index.json"; /bin/cat "$HOME/policy-$index.stderr" >&2; exit 1; fi
    /bin/cat "$HOME/policy-$index.json" ;;
*) exit 19 ;;
esac ;;
*) exit 19 ;;
esac
"#,
            last = states.len() - 1
        ),
    );
    authority(program, root)
}

fn admission(root: &std::path::Path, action: &str) -> GhCliDeliveryAuthority {
    queue_authority(
        root,
        &[queued(false, false)],
        &[("enqueuePullRequest", action)],
    )
}

#[tokio::test]
async fn policy_read_reconciliation_exhaustion_preserves_ambiguous_queue_submission() {
    let message = "Something went wrong while executing your query on 2026-11-21T18:29:14Z. Please include `2790:35FB30:99F13F9:E90DBDA:6B01E2F9` when reporting this issue.";
    for token in ["test-token", "exhausted"] {
        let root = tempfile::tempdir().assert_value();
        let error_page = json!({"errors":[{"message":message}]});
        let provider = queue_authority(
            root.path(),
            &[
                queued(false, false),
                error_page.clone(),
                error_page.clone(),
                error_page,
                queued(false, false),
            ],
            &[(
                "enqueuePullRequest",
                "printf 'HTTP 503: unavailable %s\\n' \"$GH_TOKEN\" >&2; exit 1",
            )],
        );
        for index in 1..=3 {
            std::fs::write(
                root.path().join(format!("policy-{index}.stderr")),
                format!("gh: {message}\n"),
            )
            .assert_value();
        }
        let credential = SourceDeliveryCredential::token(token);
        let error = provider
            .request_merge(&review(), credential, &TestReviewCheckpoint)
            .await
            .assert_error();
        assert!(error.retries_exhausted());
        assert_eq!(error.api_status(), None);
        assert!(!error.retryable_operation());
        assert!(!error.retryable_review_sync());
        let diagnostic = error.to_string();
        assert!(diagnostic.contains("HTTP 503"));
        assert!(!diagnostic.contains(token));
        assert!(
            diagnostic.len() <= crate::source_code_provider::MAX_SOURCE_API_DIAGNOSTIC_BYTES + 32
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("reads")).assert_value(),
            "4"
        );
        let withdrawal = provider
            .withdraw_merge_request(&review(), credential)
            .await
            .assert_error();
        assert!(
            withdrawal
                .to_string()
                .contains("submission remains unconfirmed")
        );
        assert_eq!(enqueue_count(root.path()), 1);
    }
}

#[tokio::test]
async fn queued_check_retries_revalidate_the_reviewed_head_and_current_policy() {
    for status in ["queued", "expected"] {
        let green = queue_check_state("semantic", "COMPLETED");
        let pending = queue_check_state("semantic", "QUEUED");
        let mut changed_head = green.clone();
        changed_head["data"]["repository"]["pullRequest"]["headRefOid"] = json!("d".repeat(40));
        let mut disabled_queue = green.clone();
        disabled_queue["data"]["repository"]["pullRequest"]["isMergeQueueEnabled"] = json!(false);
        disabled_queue["data"]["repository"]["pullRequest"]["baseRef"]["compare"]["behindBy"] =
            json!(2);
        for (name, recheck, current, expected) in [
            (
                "head-during-rejection",
                changed_head.clone(),
                changed_head.clone(),
                None,
            ),
            ("head", pending.clone(), changed_head, None),
            (
                "branch-rule",
                pending.clone(),
                green.clone(),
                Some(SourceMergeRequestOutcome::Pending),
            ),
            (
                "queue-disabled",
                pending.clone(),
                disabled_queue,
                Some(SourceMergeRequestOutcome::HeadUpdateRequired),
            ),
        ] {
            let root = tempfile::tempdir().assert_value();
            let provider = queue_authority(
                root.path(),
                &[green.clone(), recheck, current],
                &[(
                    "enqueuePullRequest",
                    &format!(
                        "{}; exit 1",
                        response(&required_check_rejection("semantic", status))
                    ),
                )],
            );
            let credential = SourceDeliveryCredential::token("test-token");
            let initial = provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await;
            if name == "head-during-rejection" {
                initial.assert_error();
            } else {
                assert_eq!(initial.assert_value(), SourceMergeRequestOutcome::Pending);
            }
            if name == "branch-rule" {
                std::fs::write(
                    root.path().join("branch-rules.json"),
                    json!([[{
                        "type":"required_status_checks","parameters":{"required_status_checks":[
                            {"context":"newly-required","integration_id":null}
                        ]}
                    }]])
                    .to_string(),
                )
                .assert_value();
            }
            let retried = provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await;
            if let Some(expected) = expected {
                assert_eq!(retried.assert_value(), expected, "{name}");
            } else {
                retried.assert_error();
            }
            assert_eq!(
                enqueue_count(root.path()),
                1,
                "{name} must prevent another enqueue"
            );
        }
    }
}

#[tokio::test]
async fn permanent_or_mixed_enqueue_refusals_remain_errors_when_checks_are_pending() {
    for status in ["queued", "expected"] {
        let mut policy = rejected_enqueue();
        policy["errors"][0]["message"] = json!("Policy refused");
        let mut mixed = required_check_rejection("semantic", status);
        mixed["errors"]
            .as_array_mut()
            .assert_value()
            .push(policy["errors"][0].clone());
        for rejection in [policy, mixed] {
            let root = tempfile::tempdir().assert_value();
            let provider = queue_authority(
                root.path(),
                &[
                    queue_check_state("semantic", "COMPLETED"),
                    queue_check_state("semantic", "QUEUED"),
                    queue_check_state("semantic", "COMPLETED"),
                ],
                &[(
                    "enqueuePullRequest",
                    &format!("{}; exit 1", response(&rejection)),
                )],
            );
            let error = provider
                .request_merge(
                    &review(),
                    SourceDeliveryCredential::token("test-token"),
                    &TestReviewCheckpoint,
                )
                .await
                .assert_error();
            assert!(!error.retryable_operation());
            assert!(!error.authentication_failed());
            assert_eq!(error.api_status(), None);
            assert!(error.to_string().contains("Policy refused"));
            provider
                .request_merge(
                    &review(),
                    SourceDeliveryCredential::token("test-token"),
                    &TestReviewCheckpoint,
                )
                .await
                .assert_error();
            assert_withdrawn(&provider).await;
            assert_eq!(enqueue_count(root.path()), 1);
        }
    }
}

#[tokio::test]
async fn queued_check_rejections_retain_prior_submission_uncertainty_across_retries() {
    let root = tempfile::tempdir().assert_value();
    let action = format!(
        "if [ ! -f \"$HOME/attempted\" ]; then printf seen > \"$HOME/attempted\"; printf 'HTTP 503: Unavailable\\n' >&2; exit 1; fi; {}; exit 1",
        response(&queued_check_rejection("semantic"))
    );
    let provider = admission(root.path(), &action);
    let credential = SourceDeliveryCredential::token("test-token");
    assert!(
        provider
            .request_merge(&review(), credential, &TestReviewCheckpoint)
            .await
            .assert_error()
            .retryable_operation()
    );
    for count in [2, 3] {
        assert_eq!(
            provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await
                .assert_value(),
            SourceMergeRequestOutcome::Pending
        );
        assert_eq!(enqueue_count(root.path()), count);
        let error = provider
            .withdraw_merge_request(&review(), credential)
            .await
            .assert_error();
        assert!(error.to_string().contains("submission remains unconfirmed"));
    }
}

#[tokio::test]
async fn queued_check_text_cannot_mask_authentication_or_permission_failures() {
    for reason in ["queued", "expected"] {
        for status in [401, 403] {
            let root = tempfile::tempdir().assert_value();
            let action = format!(
                "{}; printf 'HTTP {status}: Access denied\\n' >&2; exit 1",
                response(&required_check_rejection("semantic", reason))
            );
            let provider = admission(root.path(), &action);
            let error = provider
                .request_merge(
                    &review(),
                    SourceDeliveryCredential::token("test-token"),
                    &TestReviewCheckpoint,
                )
                .await
                .assert_error();
            assert_eq!(error.api_status(), Some(status));
            assert_eq!(error.authentication_failed(), status == 401);
            assert!(!error.retryable_operation());
            assert_eq!(enqueue_count(root.path()), 1);
        }
    }
}

async fn assert_withdrawn(provider: &GhCliDeliveryAuthority) {
    assert_eq!(
        provider
            .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
            .await
            .assert_value(),
        SourceMergeWithdrawal::Withdrawn
    );
}

fn response(value: &Value) -> String {
    format!("printf '%s' {}", shell_literal(&value.to_string()))
}

fn rejected_enqueue() -> Value {
    json!({
        "data": {"enqueuePullRequest": null},
        "errors": [{"type": "UNPROCESSABLE", "path": ["enqueuePullRequest"],
            "message": "A conversation must be resolved before this pull request can be merged."}]
    })
}

fn queued_check_rejection(name: &str) -> Value {
    required_check_rejection(name, "queued")
}

fn required_check_rejection(name: &str, status: &str) -> Value {
    json!({
        "data": {"enqueuePullRequest": null},
        "errors": [{"type": "UNPROCESSABLE", "path": ["enqueuePullRequest"],
            "locations": [{"line": 3, "column": 3}],
            "message": format!("Pull request Required status check \"{name}\" is {status}.")}]
    })
}

fn queue_check_state(name: &str, status: &str) -> Value {
    let mut page = queued(false, false);
    let pull = &mut page["data"]["repository"]["pullRequest"];
    pull["baseRef"]["refUpdateRule"]["requiredStatusCheckContexts"] = json!([name]);
    pull["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = json!({"contexts":{
        "nodes":[check_run(name, status, (status == "COMPLETED").then_some("SUCCESS"), true)],
        "pageInfo":{"hasNextPage":false,"endCursor":null}
    }});
    page
}

#[tokio::test]
async fn queued_check_rerun_retries_on_same_authority_after_fresh_passing_checks() {
    for (prefix, name, status) in [
        ("", "semantic", "queued"),
        ("Pull request ", "semantic", "queued"),
        ("", "Build / Linux (🚀)", "queued"),
        ("Pull request ", "Build / Linux (🚀)", "queued"),
        ("", "semantic", "expected"),
        ("Pull request ", "semantic", "expected"),
        ("", "Build / Linux (🚀)", "expected"),
        ("Pull request ", "Build / Linux (🚀)", "expected"),
    ] {
        let root = tempfile::tempdir().assert_value();
        let green = queue_check_state(name, "COMPLETED");
        let pending = queue_check_state(name, "QUEUED");
        let mut merged = queued(false, false);
        set_review_state(&mut merged, "MERGED", true);
        merged["data"]["repository"]["pullRequest"]["mergeCommit"] = json!({"oid":"c".repeat(40)});
        let mut rejection = queued_check_rejection(name);
        rejection["errors"][0]["message"] = json!(format!(
            "{prefix}Required status check \"{name}\" is {status}."
        ));
        let action = format!(
            "if [ ! -f \"$HOME/attempted\" ]; then printf seen > \"$HOME/attempted\"; {}; exit 0; fi; {}",
            response(&rejection),
            response(&enqueue_response())
        );
        let provider = queue_authority(
            root.path(),
            &[
                green.clone(),
                green.clone(),
                pending.clone(),
                pending.clone(),
                pending,
                green.clone(),
                green,
                queued(true, false),
                queued(true, false),
                merged,
            ],
            &[("enqueuePullRequest", &action)],
        );
        let credential = SourceDeliveryCredential::token("test-token");
        assert_eq!(
            provider
                .inspect_review(&review(), credential)
                .await
                .assert_value()
                .state,
            SourceReviewState::Open {
                checks: SourceChecks::Passed
            }
        );
        assert_eq!(
            provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await
                .assert_value(),
            SourceMergeRequestOutcome::Pending
        );
        assert_eq!(enqueue_count(root.path()), 1);
        assert_eq!(
            provider
                .inspect_review(&review(), credential)
                .await
                .assert_value()
                .state,
            SourceReviewState::Open {
                checks: SourceChecks::Pending
            }
        );
        assert_eq!(
            provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await
                .assert_value(),
            SourceMergeRequestOutcome::Pending
        );
        assert_eq!(
            enqueue_count(root.path()),
            1,
            "pending polls cannot enqueue"
        );
        assert_eq!(
            provider
                .inspect_review(&review(), credential)
                .await
                .assert_value()
                .state,
            SourceReviewState::Open {
                checks: SourceChecks::Passed
            }
        );
        enqueue_accepted(&provider).await;
        assert_eq!(
            enqueue_count(root.path()),
            2,
            "the settled rejection must be released"
        );
        assert_eq!(
            provider
                .inspect_review(&review(), credential)
                .await
                .assert_value()
                .state,
            SourceReviewState::Open {
                checks: SourceChecks::Pending
            }
        );
        assert_eq!(
            provider
                .request_merge(&review(), credential, &TestReviewCheckpoint)
                .await
                .assert_value(),
            SourceMergeRequestOutcome::Pending
        );
        assert_eq!(
            enqueue_count(root.path()),
            2,
            "accepted admissions cannot be replayed"
        );
        assert_eq!(
            provider
                .inspect_review(&review(), credential)
                .await
                .assert_value()
                .state,
            SourceReviewState::Merged {
                merge_revision: "c".repeat(40)
            }
        );
        let args = std::fs::read_to_string(root.path().join("mutations")).assert_value();
        assert_eq!(
            args.matches(&format!("expectedHeadOid={}", review().head_revision))
                .count(),
            2
        );
    }
}

#[tokio::test]
async fn queue_admission_is_explicit_exact_head_and_keeps_direct_policy_out() {
    let root = tempfile::tempdir().assert_value();
    let action = response(&enqueue_response());
    let provider = queue_authority(
        root.path(),
        &[queued(false, false)],
        &[("enqueuePullRequest", &action)],
    );
    assert_eq!(
        provider
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("test-token"),
                &TestReviewCheckpoint
            )
            .await
            .assert_value(),
        SourceMergeRequestOutcome::Accepted
    );
    let args = std::fs::read_to_string(root.path().join("mutations")).assert_value();
    assert!(args.contains("enqueuePullRequest(input:"));
    assert!(args.contains("pullRequestId=PR_node_17"));
    assert!(args.contains(&format!("expectedHeadOid={}", review().head_revision)));
    for forbidden in [
        "enablePullRequestAutoMerge",
        "timelineItems",
        "mergePullRequest(",
        "--admin",
        "--auto",
        "--merge",
        "--squash",
        "--rebase",
        "--match-head-commit",
    ] {
        assert!(
            !args.contains(forbidden),
            "unexpected bypass or auto-merge: {forbidden}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(root.path().join("reads")).assert_value(),
        "1"
    );
}

#[tokio::test]
async fn malformed_queue_receipts_never_become_accepted_requests() {
    let good = enqueue_response();
    let root_path = "/data/enqueuePullRequest/mergeQueueEntry";
    let mut responses = vec![
        Value::Null,
        json!({}),
        json!({"data":{"enqueuePullRequest":null}}),
    ];
    for (path, value) in [
        ("", Value::Null),
        ("/id", json!("")),
        ("/pullRequest/id", json!("other")),
        ("/pullRequest/number", json!(18)),
        ("/pullRequest/repository/nameWithOwner", json!("other/repo")),
        ("/pullRequest/baseRefName", json!("other")),
        ("/pullRequest/headRefName", json!("other")),
        ("/pullRequest/headRefOid", json!("c".repeat(40))),
        ("/enqueuedAt", Value::Null),
        ("/enqueuedAt", json!("invalid")),
    ] {
        let mut value_root = good.clone();
        *value_root
            .pointer_mut(&format!("{root_path}{path}"))
            .assert_value() = value;
        responses.push(value_root);
    }
    for reply in responses {
        let root = tempfile::tempdir().assert_value();
        let action = response(&reply);
        let provider = admission(root.path(), &action);
        let error = provider
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("test-token"),
                &TestReviewCheckpoint,
            )
            .await
            .assert_error();
        assert!(matches!(error, SourceDeliveryError::Api(_)), "{error}");
        assert_eq!(error.api_status(), None);
        assert!(!error.retryable_operation(), "{error}");
        let diagnostic = error.to_string();
        assert!(
            diagnostic.contains("invalid merge queue")
                || diagnostic.contains("GraphQL mutation failed"),
            "{diagnostic}"
        );
    }
}

#[tokio::test]
async fn queue_auth_policy_and_transport_failures_keep_the_native_error_boundary() {
    for (message, status, retryable) in [
        ("HTTP 401: Bad credentials", Some(401), false),
        ("HTTP 403: Resource not accessible", Some(403), false),
        ("HTTP 422: Validation Failed", Some(422), false),
        ("HTTP 503: Unavailable", Some(503), true),
        ("expectedHeadOid does not match", None, false),
    ] {
        let root = tempfile::tempdir().assert_value();
        let action = if status.is_some() {
            format!(
                "printf '%s\n' {} \"$GH_TOKEN\" >&2; exit 1",
                shell_literal(message)
            )
        } else {
            format!(
                "{}; exit 1",
                response(&json!({
                    "data": {"enqueuePullRequest": null},
                    "errors": [{"path": ["enqueuePullRequest"], "type":"UNPROCESSABLE",
                        "message": format!("{message} test-token")}],
                }))
            )
        };
        let provider = admission(root.path(), &action);
        let error = provider
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("test-token"),
                &TestReviewCheckpoint,
            )
            .await
            .assert_error();
        assert_eq!(error.api_status(), status, "{error}");
        assert_eq!(error.authentication_failed(), status == Some(401));
        assert_eq!(error.retryable_operation(), retryable);
        assert!(!error.to_string().contains("test-token"));
    }
}

#[tokio::test]
async fn withdrawal_disables_legacy_auto_merge_then_dequeues_and_confirms_exact_identity() {
    for disabled in [
        "printf '{}'",
        "printf 'error connecting to api.github.com\\n' >&2; exit 1",
    ] {
        let root = tempfile::tempdir().assert_value();
        let provider = queue_authority(
            root.path(),
            &[
                queued(true, true),
                queued(true, false),
                queued(false, false),
            ],
            &[
                ("disablePullRequestAutoMerge", disabled),
                ("dequeuePullRequest", "printf '{}'"),
            ],
        );
        assert_withdrawn(&provider).await;
        let args = std::fs::read_to_string(root.path().join("mutations")).assert_value();
        assert!(
            args.find("disablePullRequestAutoMerge").assert_value()
                < args.find("dequeuePullRequest").assert_value()
        );
        assert_eq!(args.matches("pullRequestId=PR_node_17").count(), 2);
        assert_eq!(
            std::fs::read_to_string(root.path().join("reads")).assert_value(),
            "3"
        );
    }
}

#[tokio::test]
async fn withdrawal_reconciles_lost_responses_but_refuses_live_or_changed_authority() {
    let mut changed = queued(false, false);
    changed["data"]["repository"]["pullRequest"]["headRefOid"] = json!("c".repeat(40));
    let mut merged = queued(false, false);
    set_review_state(&mut merged, "MERGED", true);
    merged["data"]["repository"]["pullRequest"]["mergeCommit"] = json!({"oid":"c".repeat(40)});
    for (after, expected) in [
        (queued(false, false), Some(SourceMergeWithdrawal::Withdrawn)),
        (
            merged,
            Some(SourceMergeWithdrawal::Merged {
                merge_revision: "c".repeat(40),
            }),
        ),
        (queued(true, false), None),
        (changed, None),
    ] {
        let root = tempfile::tempdir().assert_value();
        let provider = queue_authority(
            root.path(),
            &[queued(true, false), after],
            &[(
                "dequeuePullRequest",
                "printf 'error connecting to api.github.com\n' >&2; exit 1",
            )],
        );
        let result = provider
            .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
            .await;
        if let Some(expected) = expected {
            assert_eq!(result.assert_value(), expected);
        } else {
            result.assert_error();
        }
    }
}

#[tokio::test]
async fn unresolved_enqueue_cannot_turn_an_empty_observation_into_safe_withdrawal() {
    let root = tempfile::tempdir().assert_value();
    let provider = queue_authority(
        root.path(),
        &[queued(false, false)],
        &[(
            "enqueuePullRequest",
            "printf 'error connecting to api.github.com\n' >&2; exit 1",
        )],
    );
    provider
        .request_merge(
            &review(),
            SourceDeliveryCredential::token("test-token"),
            &TestReviewCheckpoint,
        )
        .await
        .assert_error();
    let error = provider
        .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
        .await
        .assert_error();
    assert!(error.to_string().contains("submission remains unconfirmed"));
}

#[tokio::test]
async fn explicit_graphql_enqueue_rejection_allows_confirmed_withdrawal() {
    let root = tempfile::tempdir().assert_value();
    let action = format!("{}; exit 1", response(&rejected_enqueue()));
    let provider = admission(root.path(), &action);
    let rejected = provider
        .request_merge(
            &review(),
            SourceDeliveryCredential::token("test-token"),
            &TestReviewCheckpoint,
        )
        .await;
    assert!(matches!(&rejected, Err(SourceDeliveryError::Api(_))));
    let error = rejected.assert_error();
    assert_eq!(
        error.api_status(),
        None,
        "GraphQL rejection does not invent HTTP status"
    );
    assert!(
        error
            .to_string()
            .contains("A conversation must be resolved")
    );
    let withdrawn = provider
        .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
        .await;
    assert_eq!(withdrawn, Ok(SourceMergeWithdrawal::Withdrawn));
}

#[tokio::test]
async fn ambiguous_graphql_errors_cannot_authorize_empty_queue_withdrawal() {
    let mut nested = rejected_enqueue();
    nested["errors"][0]["path"] = json!(["enqueuePullRequest", "mergeQueueEntry"]);
    let mut unknown = rejected_enqueue();
    unknown["errors"][0]["type"] = json!("INTERNAL");
    let mut partial = rejected_enqueue();
    partial["data"] = enqueue_response()["data"].clone();
    let mut mixed = rejected_enqueue();
    mixed["errors"]
        .as_array_mut()
        .assert_value()
        .push(unknown["errors"][0].clone());
    let mut missing_data = rejected_enqueue();
    missing_data.as_object_mut().assert_value().remove("data");
    let mut empty_errors = rejected_enqueue();
    empty_errors["errors"] = json!([]);
    for response_value in [nested, unknown, partial, mixed, missing_data, empty_errors] {
        let root = tempfile::tempdir().assert_value();
        let provider = admission(
            root.path(),
            &format!("{}; exit 1", response(&response_value)),
        );
        provider
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("test-token"),
                &TestReviewCheckpoint,
            )
            .await
            .assert_error();
        let result = provider
            .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
            .await;
        assert!(
            matches!(result, Err(error) if error.to_string().contains("submission remains unconfirmed"))
        );
    }
}

#[tokio::test]
async fn explicit_rejection_does_not_erase_prior_submission_uncertainty() {
    let root = tempfile::tempdir().assert_value();
    let action = format!(
        "if [ ! -f \"$HOME/attempted\" ]; then printf seen > \"$HOME/attempted\"; printf 'error connecting to api.github.com\\n' >&2; exit 1; fi; {}; exit 1",
        response(&rejected_enqueue())
    );
    let provider = admission(root.path(), &action);
    for _ in 0..2 {
        provider
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("test-token"),
                &TestReviewCheckpoint,
            )
            .await
            .assert_error();
    }
    let withdrawn = provider
        .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
        .await;
    assert!(
        matches!(withdrawn, Err(error) if error.to_string().contains("submission remains unconfirmed"))
    );
}

#[tokio::test]
async fn explicit_rejection_never_waives_changed_review_identity() {
    let root = tempfile::tempdir().assert_value();
    let mut changed = queued(false, false);
    changed["data"]["repository"]["pullRequest"]["headRefOid"] = json!("d".repeat(40));
    let provider = queue_authority(
        root.path(),
        &[queued(false, false), changed],
        &[(
            "enqueuePullRequest",
            &format!("{}; exit 1", response(&rejected_enqueue())),
        )],
    );
    provider
        .request_merge(
            &review(),
            SourceDeliveryCredential::token("test-token"),
            &TestReviewCheckpoint,
        )
        .await
        .assert_error();
    assert!(
        provider
            .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn cancelled_enqueue_drains_the_owned_submission_before_withdrawing() {
    let root = tempfile::tempdir().assert_value();
    let action = format!(
        "printf started > \"$HOME/started\"; while [ ! -f \"$HOME/allow-completion\" ]; do /bin/sleep 0.005; done; printf done > \"$HOME/completed\"; {}",
        response(&enqueue_response())
    );
    let provider = Arc::new(queue_authority(
        root.path(),
        &[
            queued(false, false),
            queued(true, false),
            queued(false, false),
        ],
        &[
            ("enqueuePullRequest", &action),
            ("dequeuePullRequest", "printf '{}'"),
        ],
    ));
    let owner = provider.clone();
    let task = tokio::spawn(async move {
        owner
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("test-token"),
                &TestReviewCheckpoint,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while !root.path().join("started").exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .assert_value();
    std::fs::write(root.path().join("require-completion"), "required").assert_value();
    task.abort();
    task.await.assert_error();
    let owner = provider.clone();
    let mut withdrawal = tokio::spawn(async move {
        owner
            .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
            .await
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut withdrawal)
            .await
            .is_err(),
        "withdrawal must wait for its outstanding enqueue"
    );
    std::fs::write(root.path().join("allow-completion"), "finish").assert_value();
    assert_eq!(
        withdrawal.await.assert_value().assert_value(),
        SourceMergeWithdrawal::Withdrawn
    );
    let args = std::fs::read_to_string(root.path().join("mutations")).assert_value();
    assert_eq!(args.matches("expectedHeadOid=").count(), 1);
    assert!(args.contains("dequeuePullRequest"));
}

#[tokio::test]
async fn successful_queue_admission_is_not_resubmitted_by_polling_and_rejected_auth_can_rotate() {
    let root = tempfile::tempdir().assert_value();
    let action = response(&enqueue_response());
    let provider = queue_authority(
        root.path(),
        &[
            queued(false, false),
            queued(true, false),
            queued(false, false),
        ],
        &[("enqueuePullRequest", &action)],
    );
    // A retained successful enqueue receipt must not reassert membership on a later poll.
    for expected in [
        (SourceMergeRequestOutcome::Accepted, true),
        (SourceMergeRequestOutcome::Pending, true),
        (SourceMergeRequestOutcome::Pending, false),
    ] {
        assert_eq!(
            provider
                .request_merge_with_queue(
                    &review(),
                    SourceDeliveryCredential::token("test-token"),
                    &TestReviewCheckpoint
                )
                .await
                .assert_value(),
            expected
        );
    }
    let args = std::fs::read_to_string(root.path().join("mutations")).assert_value();
    assert_eq!(args.matches("expectedHeadOid=").count(), 1);

    let root = tempfile::tempdir().assert_value();
    let action = format!(
        "if [ \"$GH_TOKEN\" = test-token ]; then printf 'HTTP 401: Bad credentials\\n' >&2; exit 1; fi; {action}"
    );
    let provider = admission(root.path(), &action);
    assert!(
        provider
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("test-token"),
                &TestReviewCheckpoint
            )
            .await
            .assert_error()
            .authentication_failed()
    );
    assert_eq!(
        provider
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("rotated-token"),
                &TestReviewCheckpoint
            )
            .await
            .assert_value(),
        SourceMergeRequestOutcome::Accepted
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("mutations"))
            .assert_value()
            .matches("expectedHeadOid=")
            .count(),
        2
    );
}

#[tokio::test]
async fn changing_auto_merge_across_policy_pages_cannot_authorize_withdrawal() {
    let mut first = queued(false, false);
    first["data"]["repository"]["pullRequest"]["commits"]["nodes"][0]["commit"]["statusCheckRollup"] =
        json!({"contexts":{"nodes":[],"pageInfo":{"hasNextPage":true,"endCursor":"cursor"}}});
    let mut second = first.clone();
    second["data"]["repository"]["pullRequest"]["autoMergeRequest"] =
        json!({"enabledAt":"2026-10-15T00:00:00Z"});
    second["data"]["repository"]["pullRequest"]["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
        ["contexts"]["pageInfo"] = json!({"hasNextPage":false,"endCursor":null});
    let root = tempfile::tempdir().assert_value();
    let provider = queue_authority(root.path(), &[json!([first, second])], &[]);
    provider
        .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
        .await
        .assert_error();
    assert!(!root.path().join("mutations").exists());
}

#[tokio::test]
async fn completed_transient_enqueues_retry_without_discarding_withdrawal_uncertainty() {
    for accepted in [true, false] {
        let root = tempfile::tempdir().assert_value();
        let recovered = if accepted {
            response(&enqueue_response())
        } else {
            "printf 'HTTP 403: Resource not accessible\\n' >&2; exit 1".to_owned()
        };
        let action = format!(
            "if [ ! -f \"$HOME/attempted\" ]; then printf seen > \"$HOME/attempted\"; printf 'HTTP 503: Unavailable\\n' >&2; exit 1; fi; {recovered}",
        );
        let states = if accepted {
            vec![
                queued(false, false),
                queued(false, false),
                queued(false, false),
                queued(false, false),
                queued(true, false),
                queued(false, false),
            ]
        } else {
            vec![queued(false, false)]
        };
        let provider = queue_authority(
            root.path(),
            &states,
            &[
                ("enqueuePullRequest", &action),
                ("dequeuePullRequest", "printf '{}'"),
            ],
        );
        assert!(
            provider
                .request_merge(
                    &review(),
                    SourceDeliveryCredential::token("test-token"),
                    &TestReviewCheckpoint
                )
                .await
                .assert_error()
                .retryable_operation()
        );
        let retried = provider
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("test-token"),
                &TestReviewCheckpoint,
            )
            .await;
        if accepted {
            assert_eq!(retried.assert_value(), SourceMergeRequestOutcome::Accepted);
        } else {
            assert_eq!(retried.assert_error().api_status(), Some(403));
        }
        let error = provider
            .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
            .await
            .assert_error();
        assert!(error.to_string().contains("submission remains unconfirmed"));
        if accepted {
            assert_withdrawn(&provider).await;
            assert_eq!(
                std::fs::read_to_string(root.path().join("reads")).assert_value(),
                "6"
            );
        }
        let args = std::fs::read_to_string(root.path().join("mutations")).assert_value();
        assert_eq!(args.matches("expectedHeadOid=").count(), 2);
        assert_eq!(args.contains("dequeuePullRequest"), accepted);
    }
}

#[tokio::test]
async fn rejected_dequeue_keeps_the_live_candidate_under_delivery_authority() {
    for status in [401, 403] {
        let root = tempfile::tempdir().assert_value();
        let refusal = format!("printf 'HTTP {status}: queue withdrawal refused\\n' >&2; exit 1");
        let provider = queue_authority(
            root.path(),
            &[queued(true, false)],
            &[("dequeuePullRequest", &refusal)],
        );
        let error = provider
            .withdraw_merge_request(&review(), SourceDeliveryCredential::token("test-token"))
            .await
            .assert_error();
        assert_eq!(
            (
                error.api_status(),
                error.authentication_failed(),
                error.retryable_operation()
            ),
            (Some(status), status == 401, false)
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("reads")).assert_value(),
            "2"
        );
    }
}

fn enqueue_count(root: &std::path::Path) -> usize {
    std::fs::read_to_string(root.join("mutations"))
        .assert_value()
        .matches("expectedHeadOid=")
        .count()
}

async fn enqueue_accepted(provider: &GhCliDeliveryAuthority) {
    assert_eq!(
        provider
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("test-token"),
                &TestReviewCheckpoint
            )
            .await
            .assert_value(),
        SourceMergeRequestOutcome::Accepted
    );
}

async fn inspect_outcome(
    root: &std::path::Path,
    provider: &GhCliDeliveryAuthority,
    value: Value,
) -> Result<SourceReviewObservation, SourceDeliveryError> {
    std::fs::write(root.join("queue-outcome.json"), value.to_string()).assert_value();
    enqueue_accepted(provider).await;
    provider
        .inspect_review(&review(), SourceDeliveryCredential::token("test-token"))
        .await
}

fn removed_queue_candidate(created_at: &str, reason: &str, checks: Vec<Value>) -> Value {
    json!({"data":{"repository":{"nameWithOwner":"acme/project","pullRequest":{
        "id":"PR_node_17","number":17,"baseRefName":"main","headRefName":"zeroshot/v2-run",
        "headRefOid":review().head_revision,"timelineItems":{"nodes":[
            {"__typename":"RemovedFromMergeQueueEvent","id":"REMOVED_17","reason":reason,"createdAt":created_at,
             "beforeCommit":{"oid":"c".repeat(40),"statusCheckRollup":{"contexts":{
                 "nodes":checks,"pageInfo":{"hasNextPage":false,"endCursor":null}
             }}}}
        ]}
    }}}})
}

#[tokio::test]
async fn removed_queue_candidate_returns_ci_feedback_before_an_explicit_new_admission() {
    let root = tempfile::tempdir().assert_value();
    let provider = queue_authority(
        root.path(),
        &[
            queued(false, false),
            queued(true, false),
            queued(false, false),
        ],
        &[("enqueuePullRequest", &response(&enqueue_response()))],
    );
    let outcome = removed_queue_candidate(
        "2026-11-09T01:30:00Z",
        "failed_checks",
        vec![
            check_run("required", "COMPLETED", Some("FAILURE"), true),
            check_run("coverage-check", "COMPLETED", Some("FAILURE"), false),
        ],
    );
    std::fs::write(
        root.path().join("queue-outcome.json"),
        json!([outcome]).to_string(),
    )
    .assert_value();
    std::fs::write(
        root.path().join("job-log"),
        "##[error]coverage reporter download failed",
    )
    .assert_value();
    enqueue_accepted(&provider).await;
    assert!(matches!(
        provider
            .inspect_review(&review(), SourceDeliveryCredential::token("test-token"))
            .await
            .assert_value()
            .state,
        SourceReviewState::Open {
            checks: SourceChecks::Pending
        }
    ));
    let (failed, membership) = provider
        .inspect_review_with_queue(&review(), SourceDeliveryCredential::token("test-token"))
        .await
        .assert_value();
    assert_eq!(membership, Some(false));
    let SourceReviewState::Open {
        checks: SourceChecks::Failed { diagnostic },
    } = failed.state
    else {
        panic!("queue failure must be routed as CI feedback");
    };
    for expected in [
        "removed candidate",
        &"c".repeat(40),
        "failed_checks",
        "coverage-check",
        "coverage reporter download failed",
    ] {
        assert!(diagnostic.contains(expected), "{diagnostic}");
    }
    assert_eq!(
        provider
            .request_merge(
                &review(),
                SourceDeliveryCredential::token("test-token"),
                &TestReviewCheckpoint
            )
            .await
            .assert_value(),
        SourceMergeRequestOutcome::Pending
    );
    assert_eq!(enqueue_count(root.path()), 1);
    assert_withdrawn(&provider).await;
    enqueue_accepted(&provider).await;
    assert_eq!(enqueue_count(root.path()), 2);
}

#[tokio::test]
async fn queue_failure_evidence_is_bound_to_the_current_admission_and_review() {
    for (pointer, value, expected) in [
        (
            "/data/repository/pullRequest/timelineItems/nodes/0/createdAt",
            json!("2026-11-09T00:59:59Z"),
            "ignored",
        ),
        (
            "/data/repository/pullRequest/timelineItems/nodes/0/createdAt",
            json!("2026-11-09T01:00:00Z"),
            "feedback",
        ),
        (
            "/data/repository/pullRequest/timelineItems/nodes/0/createdAt",
            json!("2026-11-09T02:00:00Z"),
            "feedback",
        ),
        (
            "/data/repository/nameWithOwner",
            json!("other/repo"),
            "rejected",
        ),
        (
            "/data/repository/pullRequest/id",
            json!("OTHER_PR_NODE"),
            "rejected",
        ),
        (
            "/data/repository/pullRequest/headRefOid",
            json!("d".repeat(40)),
            "rejected",
        ),
        (
            "/data/repository/pullRequest/timelineItems/nodes/0/beforeCommit/oid",
            json!("invalid"),
            "rejected",
        ),
        (
            "/data/repository/pullRequest/timelineItems/nodes/0/createdAt",
            json!("invalid"),
            "rejected",
        ),
        (
            "/data/repository/pullRequest/timelineItems/nodes/0/reason",
            json!("merged"),
            "ignored",
        ),
    ] {
        let root = tempfile::tempdir().assert_value();
        let provider = admission(root.path(), &response(&enqueue_response()));
        let mut outcome = removed_queue_candidate(
            "2026-11-09T01:30:00Z",
            "failed_checks",
            vec![check_run("required", "COMPLETED", Some("FAILURE"), true)],
        );
        *outcome.pointer_mut(pointer).assert_value() = value;
        std::fs::write(
            root.path().join("job-log"),
            "##[error]required check failed",
        )
        .assert_value();
        let observed = inspect_outcome(root.path(), &provider, json!([outcome])).await;
        match expected {
            "rejected" => {
                observed.assert_error();
            }
            "feedback" => assert!(matches!(
                observed.assert_value().state,
                SourceReviewState::Open {
                    checks: SourceChecks::Failed { .. }
                }
            )),
            _ => assert!(!matches!(
                observed.assert_value().state,
                SourceReviewState::Open {
                    checks: SourceChecks::Failed { .. }
                }
            )),
        }
        assert_eq!(enqueue_count(root.path()), 1);
    }
}

#[tokio::test]
async fn queue_candidate_check_pagination_is_complete_and_generation_stable() {
    for bad_page in [false, true] {
        let root = tempfile::tempdir().assert_value();
        let provider = admission(root.path(), &response(&enqueue_response()));
        let mut first = removed_queue_candidate(
            "2026-11-09T01:30:00Z",
            "failed_checks",
            vec![check_run("required", "COMPLETED", Some("FAILURE"), true)],
        );
        let connection = "/data/repository/pullRequest/timelineItems/nodes/0/beforeCommit/statusCheckRollup/contexts";
        first.pointer_mut(connection).assert_value()["pageInfo"] =
            json!({"hasNextPage":true,"endCursor":"next"});
        let mut second = removed_queue_candidate(
            "2026-11-09T01:30:00Z",
            "failed_checks",
            vec![check_run(
                "coverage-check",
                "COMPLETED",
                Some("FAILURE"),
                false,
            )],
        );
        if bad_page {
            second["data"]["repository"]["pullRequest"]["timelineItems"]["nodes"][0]["id"] =
                json!("NEW_REMOVAL");
        }
        std::fs::write(
            root.path().join("job-log"),
            "##[error]same queue candidate failed",
        )
        .assert_value();
        let observed = inspect_outcome(root.path(), &provider, json!([first, second])).await;
        if bad_page {
            observed.assert_error();
        } else {
            let SourceReviewState::Open {
                checks: SourceChecks::Failed { diagnostic },
            } = observed.assert_value().state
            else {
                panic!("missing queue failure");
            };
            assert!(diagnostic.contains("coverage-check"), "{diagnostic}");
        }
    }
}
