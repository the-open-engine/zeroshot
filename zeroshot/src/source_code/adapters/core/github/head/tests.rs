use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::{Value, json};

use super::*;
use crate::native_v2_candidate::test_support::{TestGitRepository, commit_all, git, git_output};

const OLD_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NEW_HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";

fn review() -> SourceReviewReceipt {
    SourceReviewReceipt {
        review_id: "17".to_owned(),
        repository: "acme/project".to_owned(),
        target_branch: "main".to_owned(),
        head_branch: "zeroshot/v2-run".to_owned(),
        head_revision: OLD_HEAD.to_owned(),
    }
}

fn response(overrides: impl FnOnce(&mut Value)) -> Value {
    let mut value = json!({
        "data": {
            "updatePullRequestBranch": {
                "pullRequest": {
                    "id": "PR_node_17",
                    "number": 17,
                    "repository": {"nameWithOwner": "acme/project"},
                    "baseRefName": "main",
                    "headRefName": "zeroshot/v2-run",
                    "headRefOid": NEW_HEAD
                }
            }
        }
    });
    overrides(&mut value);
    value
}

#[test]
fn cas_update_variables_pin_the_expected_head() {
    assert!(UPDATE_HEAD_MUTATION.contains("updatePullRequestBranch"));
    assert!(UPDATE_HEAD_MUTATION.contains("updateMethod: MERGE"));
    assert_eq!(
        update_variables("PR_node_17", OLD_HEAD),
        json!({"pullRequestId":"PR_node_17","expectedHeadOid":OLD_HEAD})
    );
}

#[test]
fn mutation_response_authorizes_only_one_exact_head_transition() {
    let updated = updated_receipt(response(|_| {}), &review(), "PR_node_17").assert_value();
    assert_eq!(updated.head_revision, NEW_HEAD);
}

#[test]
fn head_update_refusals_name_each_failed_condition_without_echoing_values() {
    let mut cases = vec![
        (json!(null), "invalid response schema"),
        (json!({"data": {}}), "mutation payload is missing"),
        (
            json!({"data": {"updatePullRequestBranch": {}}}),
            "PR is missing",
        ),
    ];
    let hostile = format!("test-token\u{1b}[31m{}", "λ🦀".repeat(20_000));
    for (field, value, reason) in [
        ("id", json!(hostile), "PR node ID differs"),
        ("number", json!(18), "PR number differs"),
        (
            "repository",
            json!({"nameWithOwner":hostile}),
            "repository differs",
        ),
        ("baseRefName", json!(hostile), "base branch differs"),
        ("headRefName", json!(hostile), "head branch differs"),
        ("headRefOid", json!(hostile), "head revision is invalid"),
        ("headRefOid", json!(OLD_HEAD), "head revision is unchanged"),
        ("id", json!([hostile]), "invalid response schema"),
    ] {
        cases.push((
            response(|wire| {
                wire["data"]["updatePullRequestBranch"]["pullRequest"][field] = value;
            }),
            reason,
        ));
    }
    for (value, reason) in cases {
        let error = updated_receipt(value, &review(), "PR_node_17").assert_error();
        let text = format!("{error}\n{error:?}");
        assert!(text.contains("GitHub update review head"), "{text}");
        assert!(text.contains(reason), "{text}");
        assert!(!text.contains("test-token"));
        assert!(!text.contains('\u{1b}'));
        assert!(text.len() < 1024);
        assert!(!error.retryable_operation());
        assert!(!error.retryable_review_sync());
        assert!(!error.authentication_failed());
        assert!(!error.cleanup_unconfirmed());
        assert_eq!(error.api_status(), None);
        assert!(!matches!(
            error,
            SourceDeliveryError::Identity(_) | SourceDeliveryError::Repairable(_)
        ));
    }
}

#[tokio::test]
async fn fetched_head_adoption_accepts_only_the_authorized_transition_and_its_retry() {
    let repository = TestGitRepository::candidate();
    let workspace = &repository.workspace;
    git(
        workspace,
        &[
            "-c",
            "user.name=GitHub",
            "-c",
            "user.email=noreply@github.com",
            "commit",
            "--allow-empty",
            "--message",
            "previous",
        ],
    );
    let previous_head = git_output(workspace, &["rev-parse", "HEAD"]);
    git(
        workspace,
        &[
            "-c",
            "user.name=GitHub",
            "-c",
            "user.email=noreply@github.com",
            "commit",
            "--allow-empty",
            "--message",
            "updated",
        ],
    );
    let updated_head = git_output(workspace, &["rev-parse", "HEAD"]);
    let mut previous = review();
    previous.head_revision = previous_head.clone();
    let mut updated = previous.clone();
    updated.head_revision = updated_head.clone();
    let authority = GhCliDeliveryAuthority::new(GhCliAuthorityConfig {
        git_identity: None,
        git_program: PathBuf::from("git"),
        gh_program: PathBuf::from("/usr/bin/false"),
        home_directory: repository.root.path().to_path_buf(),
        api_deadline: Duration::from_secs(5),
        push_deadline: Duration::from_secs(5),
    });
    let context = HeadUpdateContext {
        authority: &authority,
        workspace,
        credential: SourceDeliveryCredential::token("test-token"),
    };

    git(workspace, &["reset", "--hard", &repository.base]);
    let mismatch = adopt_fetched_head(context, (&previous, &updated))
        .await
        .assert_error()
        .to_string();
    assert!(mismatch.contains(&format!("expected HEAD {previous_head}")));
    assert!(mismatch.contains(&format!("actual HEAD {}", repository.base)));

    git(workspace, &["reset", "--hard", &previous_head]);
    let private_filename = workspace.join("dirty-test-token.txt");
    std::fs::write(&private_filename, "keep work").assert_value();
    let dirty = adopt_fetched_head(context, (&previous, &updated))
        .await
        .assert_error()
        .to_string();
    assert!(dirty.contains("git status --porcelain=v1"));
    assert!(dirty.contains("?? dirty-[REDACTED].txt"));
    assert!(!dirty.contains("test-token"));
    std::fs::remove_file(private_filename).assert_value();
    adopt_fetched_head(context, (&previous, &updated))
        .await
        .assert_value();
    assert_eq!(git_output(workspace, &["rev-parse", "HEAD"]), updated_head);
    adopt_fetched_head(context, (&previous, &updated))
        .await
        .assert_value();
}

struct SeparateHistory {
    repository: TestGitRepository,
    external: PathBuf,
    published: SourceReviewReceipt,
    authority: GhCliDeliveryAuthority,
}

impl SeparateHistory {
    fn new() -> Self {
        let repository = TestGitRepository::candidate();
        std::fs::write(repository.workspace.join("result.txt"), "candidate\n").assert_value();
        commit_all(&repository.workspace, "candidate");
        let mut published = review();
        published.head_revision = git_output(&repository.workspace, &["rev-parse", "HEAD"]);
        git(
            &repository.workspace,
            &["push", "origin", "HEAD:refs/heads/zeroshot/v2-run"],
        );
        let external = repository.root.child("external");
        git(
            repository.root.path(),
            &[
                "clone",
                "--branch",
                "zeroshot/v2-run",
                repository.remote.to_str().assert_value(),
                external.to_str().assert_value(),
            ],
        );
        // Contained delivery removes URL rewrites from the workspace configuration, so the
        // fixture remote is the transport's own remote rather than a rewritten GitHub URL.
        let transport = crate::native_v2_delivery::transport::GitTransport::new(
            crate::native_v2_delivery::transport::GitTransportConfig {
                git_program: "git".into(),
                workspace: repository.workspace.clone(),
                home_directory: repository.root.path().to_owned(),
                private_directory: repository.root.path().to_owned(),
                identity: None,
                local_environment: None,
                deadline: Duration::from_secs(5),
            },
            &repository.remote,
        );
        let authority = GhCliDeliveryAuthority::new(GhCliAuthorityConfig {
            git_identity: None,
            git_program: "git".into(),
            gh_program: "/usr/bin/false".into(),
            home_directory: repository.root.path().to_owned(),
            api_deadline: Duration::from_secs(5),
            push_deadline: Duration::from_secs(5),
        })
        .with_git_transport(transport);
        Self {
            repository,
            external,
            published,
            authority,
        }
    }

    fn advance_remote(&self, name: &str, contents: &str) -> SourceReviewReceipt {
        std::fs::write(self.external.join(name), contents).assert_value();
        commit_all(&self.external, "remote update");
        git(
            &self.external,
            &["push", "origin", "HEAD:refs/heads/zeroshot/v2-run"],
        );
        let mut observed = self.published.clone();
        observed.head_revision = git_output(&self.external, &["rev-parse", "HEAD"]);
        observed
    }

    fn rewrite_remote(&self) -> SourceReviewReceipt {
        git(&self.external, &["reset", "--hard", &self.repository.base]);
        std::fs::write(self.external.join("rewritten.txt"), "rewritten\n").assert_value();
        commit_all(&self.external, "human rewrite");
        git(
            &self.external,
            &[
                "push",
                "--force",
                "origin",
                "HEAD:refs/heads/zeroshot/v2-run",
            ],
        );
        let mut observed = self.published.clone();
        observed.head_revision = git_output(&self.external, &["rev-parse", "HEAD"]);
        observed
    }

    async fn reconcile(
        &self,
        observed: &SourceReviewReceipt,
        authorized: bool,
    ) -> SourceReconciliationOutcome {
        self.reconcile_with_mode(observed, authorized, false).await
    }

    async fn reconcile_with_mode(
        &self,
        observed: &SourceReviewReceipt,
        authorized: bool,
        adopting_existing: bool,
    ) -> SourceReconciliationOutcome {
        super::reconcile(
            &self.authority,
            SourceHeadReconciliation {
                require_fast_forward: false,
                workspace: &self.repository.workspace,
                published: &self.published,
                observed,
                commit_message: "Preserve repair changes",
                authorized_update: authorized,
                adopting_existing,
            },
            SourceDeliveryCredential::token("test-token"),
        )
        .await
        .assert_value()
    }
}

#[tokio::test]
async fn real_reconciliation_fetches_remote_objects_before_needs_work() {
    let history = SeparateHistory::new();
    let observed = history.advance_remote("remote.txt", "remote work\n");
    let before = std::process::Command::new("git")
        .arg("-C")
        .arg(&history.repository.workspace)
        .args(["cat-file", "-e", &observed.head_revision])
        .status()
        .assert_value();
    assert!(
        !before.success(),
        "the remote commit must not already exist locally"
    );
    assert!(matches!(
        history.reconcile(&observed, false).await,
        SourceReconciliationOutcome::NeedsWork(_)
    ));
    assert_eq!(
        git_output(&history.repository.workspace, &["rev-parse", "HEAD"]),
        observed.head_revision
    );
    assert_eq!(
        std::fs::read_to_string(history.repository.workspace.join("remote.txt")).assert_value(),
        "remote work\n"
    );
}

#[tokio::test]
async fn real_reconciliation_preserves_dirty_repairs_and_local_commits() {
    for committed in [false, true] {
        let history = SeparateHistory::new();
        let observed = history.advance_remote("remote.txt", "remote work\n");
        std::fs::write(
            history.repository.workspace.join("repair.txt"),
            "repair work\n",
        )
        .assert_value();
        if committed {
            commit_all(&history.repository.workspace, "agent repair");
        }
        let before = git_output(&history.repository.workspace, &["rev-parse", "HEAD"]);
        assert!(matches!(
            history.reconcile(&observed, true).await,
            SourceReconciliationOutcome::NeedsWork(_)
        ));
        git(
            &history.repository.workspace,
            &["merge-base", "--is-ancestor", &before, "HEAD"],
        );
        git(
            &history.repository.workspace,
            &[
                "merge-base",
                "--is-ancestor",
                &observed.head_revision,
                "HEAD",
            ],
        );
        assert_eq!(
            std::fs::read_to_string(history.repository.workspace.join("repair.txt")).assert_value(),
            "repair work\n"
        );
    }
}

#[tokio::test]
async fn real_reconciliation_materializes_conflict_without_discarding_repairs() {
    let history = SeparateHistory::new();
    let observed = history.advance_remote("result.txt", "remote replacement\n");
    std::fs::write(
        history.repository.workspace.join("result.txt"),
        "local repair\n",
    )
    .assert_value();
    let outcome = history.reconcile(&observed, false).await;
    let SourceReconciliationOutcome::NeedsWork(diagnostic) = outcome else {
        panic!("expected conflict");
    };
    assert!(diagnostic.contains("CONFLICT"));
    assert!(
        !git_output(
            &history.repository.workspace,
            &["diff", "--name-only", "--diff-filter=U"]
        )
        .is_empty()
    );
    assert_eq!(
        git_output(&history.repository.workspace, &["rev-parse", "MERGE_HEAD"]),
        observed.head_revision
    );
    assert_eq!(
        git_output(&history.repository.workspace, &["show", "HEAD:result.txt"]),
        "local repair"
    );
}

#[tokio::test]
async fn real_reconciliation_refuses_rewritten_remote_without_changing_local_work() {
    let history = SeparateHistory::new();
    let observed = history.rewrite_remote();
    let diagnostic = assert_refusal_preserves_repairs(&history, &observed, false).await;
    assert_eq!(
        diagnostic,
        format!(
            "remote history was rewritten: published head {}; observed head {}; local work was preserved",
            history.published.head_revision, observed.head_revision,
        ),
    );
}

#[tokio::test]
async fn adopted_reconciliation_refuses_divergent_remote_without_changing_local_work() {
    let history = SeparateHistory::new();
    let observed = history.rewrite_remote();
    assert_refusal_preserves_repairs(&history, &observed, true).await;
}

#[tokio::test]
async fn real_reconciliation_preserves_the_authorized_clean_fast_forward_path() {
    let history = SeparateHistory::new();
    let observed = history.advance_remote("remote.txt", "base update\n");
    assert_eq!(
        history.reconcile(&observed, true).await,
        SourceReconciliationOutcome::Adopted
    );
    assert_eq!(
        history.reconcile(&observed, true).await,
        SourceReconciliationOutcome::Unchanged
    );
}

#[tokio::test]
async fn real_reconciliation_refuses_lost_local_anchor_with_checkpoint_recovery() {
    let history = SeparateHistory::new();
    git(
        &history.repository.workspace,
        &["reset", "--hard", &history.repository.base],
    );
    let diagnostic = assert_refusal_preserves_repairs(&history, &history.published, false).await;
    for expected in [
        format!("published head {}", history.published.head_revision),
        format!("branch {}", history.published.head_branch),
        format!("local head {}", history.repository.base),
        "zeroshot checkpoints RUN_ID".to_owned(),
        "zeroshot resume RUN_ID --from-checkpoint CHECKPOINT_ID --discard-workspace-changes"
            .to_owned(),
        "checkpoint taken before the rewrite".to_owned(),
    ] {
        assert!(diagnostic.contains(&expected), "{diagnostic}");
    }
}

async fn assert_refusal_preserves_repairs(
    history: &SeparateHistory,
    observed: &SourceReviewReceipt,
    adopting_existing: bool,
) -> String {
    std::fs::write(
        history.repository.workspace.join("repair.txt"),
        "preserve\n",
    )
    .assert_value();
    let before = git_output(&history.repository.workspace, &["rev-parse", "HEAD"]);
    let status_before = git_output(
        &history.repository.workspace,
        &["status", "--porcelain=v1", "--untracked-files=all"],
    );
    let remote_before = git_output(&history.repository.remote, &["show-ref"]);
    let SourceReconciliationOutcome::Refused(diagnostic) = history
        .reconcile_with_mode(observed, false, adopting_existing)
        .await
    else {
        panic!("expected refusal");
    };
    assert_eq!(
        git_output(&history.repository.workspace, &["rev-parse", "HEAD"]),
        before
    );
    assert_eq!(
        std::fs::read_to_string(history.repository.workspace.join("repair.txt")).assert_value(),
        "preserve\n"
    );
    assert_eq!(
        git_output(
            &history.repository.workspace,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        ),
        status_before,
    );
    assert_eq!(
        git_output(&history.repository.remote, &["show-ref"]),
        remote_before,
    );
    diagnostic
}
