use super::*;
use crate::native_v2_candidate::test_support::{TestGitRepository, commit_all, git, git_output};
use crate::native_v2_runner::test_support::control_with_capacity;
use crate::source_code_provider::adapters::core::{
    GhCliAuthorityConfig, GhCliDeliveryAuthority,
    github::{test_policy_page, test_transport},
    http_fixture::{self, IntoResponse, Json, Response},
};
use openengine_cluster_protocol::{FieldName, RunId, WorkerErrorCode};
use std::sync::Mutex;
use tokio::sync::Notify;

#[derive(Clone, Copy, Debug)]
enum Case {
    Preflight,
    Withdrawn,
    LostAck,
    Live,
    Merged,
    LostUpdateReceipt,
    MutationIdentity(&'static str),
    ObservedIdentity(&'static str),
}

struct Fixture {
    case: Case,
    repo: TestGitRepository,
    adapter: NativeV2DeliveryAdapter,
    previous: SourceReviewReceipt,
    updated: SourceReviewReceipt,
    started: Arc<Notify>,
    release: Arc<Notify>,
    calls: Arc<Mutex<Vec<String>>>,
    server: tokio::task::JoinHandle<()>,
}

impl Fixture {
    async fn new(case: Case) -> Self {
        let repo = TestGitRepository::delivery();
        let branch = "feature/head-handoff";
        git(&repo.workspace, &["checkout", "-b", branch]);
        commit_all(&repo.workspace, "reviewed candidate");
        let previous = SourceReviewReceipt {
            repository: "acme/project".into(),
            review_id: "17".into(),
            target_branch: "main".into(),
            head_branch: branch.into(),
            head_revision: git_output(&repo.workspace, &["rev-parse", "HEAD"]),
        };
        git(&repo.workspace, &["push", "origin", branch]);
        let external = repo.root.child("external");
        git(
            repo.root.path(),
            &[
                "clone",
                "--branch",
                branch,
                repo.remote.to_str().unwrap(),
                external.to_str().unwrap(),
            ],
        );
        std::fs::write(external.join("base-update.txt"), "advanced base\n").unwrap();
        commit_all(&external, "prepare forge update");
        git(&external, &["push", "origin", "HEAD:refs/heads/prepared"]);
        let updated = SourceReviewReceipt {
            head_revision: git_output(&external, &["rev-parse", "HEAD"]),
            ..previous.clone()
        };
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (listener, address) = http_fixture::loopback().await;
        let server = {
            let (started, release, calls) = (started.clone(), release.clone(), calls.clone());
            let (previous, updated, remote, base) = (
                previous.clone(),
                updated.clone(),
                repo.remote.clone(),
                repo.base.clone(),
            );
            tokio::spawn(http_fixture::serve_async(listener, move |request| {
                let (started, release, calls) = (started.clone(), release.clone(), calls.clone());
                let (previous, updated, remote, base) = (
                    previous.clone(),
                    updated.clone(),
                    remote.clone(),
                    base.clone(),
                );
                async move {
                    assert_eq!(request.headers["authorization"], "Bearer test-token");
                    if request.method == reqwest::Method::GET {
                        assert_eq!(
                            request.uri.path(),
                            "/repos/acme/project/rules/branches/main"
                        );
                        return Json(json!([])).into_response();
                    }
                    let body: Value = serde_json::from_slice(&request.body).unwrap();
                    let query = body["query"].as_str().unwrap();
                    if query.contains("updatePullRequestBranch") {
                        assert_eq!(body["variables"]["expectedHeadOid"], previous.head_revision);
                        assert_eq!(body["variables"]["pullRequestId"], "PR_node_17");
                        calls.lock().unwrap().push("update".into());
                        git(
                            &remote,
                            &[
                                "update-ref",
                                &format!("refs/heads/{}", previous.head_branch),
                                &updated.head_revision,
                                &previous.head_revision,
                            ],
                        );
                        if !matches!(case, Case::Preflight) {
                            started.notify_one();
                            release.notified().await;
                        }
                        if matches!(case, Case::LostUpdateReceipt) {
                            return Response::disconnected();
                        }
                        let mut pull = json!({"id":"PR_node_17", "number":17,
                            "repository":{"nameWithOwner":updated.repository},
                            "baseRefName":updated.target_branch, "headRefName":updated.head_branch,
                            "headRefOid":updated.head_revision});
                        if let Case::MutationIdentity(field) = case {
                            change_identity(&mut pull, field);
                        }
                        return Json(
                            json!({"data":{"updatePullRequestBranch":{"pullRequest":pull}}}),
                        )
                        .into_response();
                    }
                    let pause_preflight = matches!(case, Case::Preflight) && {
                        let mut calls = calls.lock().unwrap();
                        if calls.is_empty() {
                            calls.push("preflight".into());
                            true
                        } else {
                            false
                        }
                    };
                    if pause_preflight {
                        started.notify_one();
                        release.notified().await;
                    }
                    let mut calls = calls.lock().unwrap();
                    if query.contains("disablePullRequestAutoMerge")
                        || query.contains("dequeuePullRequest")
                    {
                        let action = if query.contains("disablePullRequestAutoMerge") {
                            "disable"
                        } else {
                            "dequeue"
                        };
                        assert_eq!(body["variables"]["pullRequestId"], "PR_node_17");
                        calls.push(action.into());
                        return if matches!(case, Case::LostAck) {
                            Response::disconnected()
                        } else {
                            Json(json!({"data":{}})).into_response()
                        };
                    }
                    let advanced = calls.iter().any(|call| call == "update");
                    let mut policy = test_policy_page(
                        "MERGEABLE",
                        if advanced { "CLEAN" } else { "BEHIND" },
                        None,
                        (false, None),
                    );
                    let current = if advanced { &updated } else { &previous };
                    let pull = &mut policy["data"]["repository"]["pullRequest"];
                    pull["headRefName"] = json!(current.head_branch);
                    pull["headRefOid"] = json!(current.head_revision);
                    pull["baseRef"]["target"]["oid"] = json!(base);
                    pull["baseRef"]["compare"] = json!({
                        "behindBy": if advanced { 0 } else { 1 },
                        "baseTarget": {"oid":base},
                        "headTarget": {"oid":current.head_revision},
                    });
                    pull["baseRef"]["branchProtectionRule"] = json!({
                        "requiresStatusChecks":true,
                        "requiresStrictStatusChecks":true,
                    });
                    if advanced {
                        pull["isInMergeQueue"] = json!(!calls.iter().any(|call| call == "dequeue"));
                        pull["autoMergeRequest"] = if matches!(case, Case::Live)
                            || !calls.iter().any(|call| call == "disable")
                        {
                            json!({"enabledAt":"2026-10-15T00:00:00Z"})
                        } else {
                            Value::Null
                        };
                        if matches!(case, Case::Merged) {
                            pull["state"] = json!("MERGED");
                            pull["merged"] = json!(true);
                            pull["mergeCommit"] = json!({"oid":"d".repeat(40)});
                        }
                        if let Case::ObservedIdentity(field) = case {
                            if field == "repository" {
                                policy["data"]["repository"]["nameWithOwner"] =
                                    json!("other/project");
                            } else {
                                change_identity(pull, field);
                            }
                        }
                    }
                    calls.push("read".into());
                    Json(policy).into_response()
                }
            }))
        };
        let authority = GhCliDeliveryAuthority::new(GhCliAuthorityConfig {
            api_deadline: Duration::from_secs(5),
            ..GhCliAuthorityConfig::hosted(repo.root.path().into())
        })
        .with_test_api(&address)
        .with_git_transport(test_transport(&repo));
        let adapter = NativeV2DeliveryAdapter::new(
            NativeV2DeliveryConfig {
                workspace: repo.workspace.clone(),
                local_branch: Some(branch.into()),
                delivery_run_id: RunId::new("head-handoff"),
                adopt_existing_delivery: false,
                git_identity: None,
                commit_identity: None,
                commit_co_author: None,
                git_program: "/usr/bin/git".into(),
                target: DeliveryTarget::new("acme/project", "main", repo.base.clone()).unwrap(),
                poll: DeliveryPollPolicy::new(1, Duration::ZERO).unwrap(),
            },
            Arc::new(authority),
        );
        assert!(adapter.record_published(previous.clone()).is_ok());
        Self {
            case,
            repo,
            adapter,
            previous,
            updated,
            started,
            release,
            calls,
            server,
        }
    }

    async fn interrupt(
        &self,
        original: Result<WorkerOutcome, NodeRunnerError>,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        let (cancel, mut control, _output) = control_with_capacity(32);
        let response = NodeResponseContract::Verifier {
            output: delivery_result_schema(DeliveryMode::MergeV3).unwrap(),
            signals: BTreeMap::from([(
                FieldName::new(DELIVERY_SIGNAL_FIELD).unwrap(),
                delivery_signal_labels(DeliveryMode::MergeV3).unwrap(),
            )]),
            diagnostic: delivery_diagnostic_schema().unwrap(),
        };
        let mut credentials = DeliveryCredentials {
            environment: None,
            token_file: None,
            token: "test-token".into(),
            git: None,
            forge_field: Some(GITHUB_TOKEN_ENV),
            github_git_token: "test-token".into(),
            token_from_environment: false,
            diagnostic_secrets: vec![],
        };
        let manifest = Value::Null;
        let mut drive = ReviewDrive {
            adapter: &self.adapter,
            mode: DeliveryMode::MergeV3,
            response: &response,
            review: self.previous.clone(),
            credentials: &mut credentials,
            pull_request_feedback: PullRequestFeedback::Consider,
            manifest: &manifest,
            control: &mut control,
        };
        {
            // Exercise the retained native CAS contract directly. Ordinary GitHub
            // strict integration now prepares the candidate locally.
            self.adapter.state.lock().unwrap().pending_head = Some(PendingHead {
                previous: self.previous.clone(),
                updated: None,
            });
            let update = self.adapter.authority.update_review_head(
                &self.repo.workspace,
                &self.previous,
                drive.credentials.current(),
            );
            tokio::pin!(update);
            tokio::select! {
                result = &mut update => panic!("update returned before receipt release: {}", result.is_ok()),
                () = self.started.notified() => {}
            }
        }
        assert!(
            self.adapter
                .delivery_state()
                .pending_head
                .unwrap()
                .updated
                .is_none()
        );
        if !matches!(self.case, Case::Preflight) {
            let reconciled = self
                .adapter
                .reconcile_updated_head(&mut drive, &self.updated)
                .await
                .unwrap_or_else(|_| panic!("native reconciliation did not return a decision"));
            assert!(
                matches!(reconciled, SourceReconciliationOutcome::Refused(ref diagnostic) if diagnostic.contains("cannot be fast-forwarded"))
            );
        }
        if matches!(&original, Err(NodeRunnerError::Cancelled)) {
            cancel.send(true).unwrap();
        }
        // The original delivery stops while the mutation's receipt is still unavailable.
        self.release.notify_one();
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            self.adapter.finish_merge_handoff(
                (DeliveryMode::MergeV3, &response, &control),
                &mut credentials,
                original,
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            git_output(&self.repo.workspace, &["rev-parse", "HEAD"]),
            self.previous.head_revision
        );
        assert!(git_output(&self.repo.workspace, &["status", "--porcelain=v1"]).is_empty());
        assert_eq!(
            git_output(
                &self.repo.remote,
                &["rev-parse", &self.previous.head_branch]
            ),
            if matches!(self.case, Case::Preflight) {
                self.previous.head_revision.as_str()
            } else {
                self.updated.head_revision.as_str()
            }
        );
        assert_eq!(
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|call| *call == "update")
                .count(),
            usize::from(!matches!(self.case, Case::Preflight))
        );
        result
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn change_identity(pull: &mut Value, field: &str) {
    pull[field] = match field {
        "number" => json!(18),
        "repository" => json!({"nameWithOwner":"other/project"}),
        "headRefOid" => json!("e".repeat(40)),
        _ => json!("different"),
    };
}

#[tokio::test]
async fn preflight_cancellation_never_dispatches_a_head_update() {
    let fixture = Fixture::new(Case::Preflight).await;
    assert_eq!(
        fixture.interrupt(Err(NodeRunnerError::Cancelled)).await,
        Err(NodeRunnerError::Cancelled)
    );
    assert!(
        !fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|call| matches!(call.as_str(), "update" | "disable" | "dequeue"))
    );
}

#[tokio::test]
async fn pre_receipt_handoff_preserves_failure_and_cancellation_after_owned_update() {
    for case in [Case::Withdrawn, Case::LostAck] {
        for original in [
            Err(NodeRunnerError::Cancelled),
            Err(NodeRunnerError::DriverDetail(
                "original failure test-token".into(),
            )),
            Ok(WorkerOutcome::declared_failure(WorkerErrorCode::Crash)),
            Err(NodeRunnerError::CleanupUnconfirmed),
        ] {
            let fixture = Fixture::new(case).await;
            let result = fixture.interrupt(original.clone()).await;
            assert_eq!(result, original, "{case:?}");
            let calls = fixture.calls.lock().unwrap();
            assert!(
                calls.iter().position(|call| call == "disable").unwrap()
                    < calls.iter().position(|call| call == "dequeue").unwrap()
            );
            assert_eq!(calls.last().unwrap(), "read");
            assert!(
                fixture
                    .adapter
                    .publication_diagnostic()
                    .contains(&fixture.updated.head_revision)
            );
        }
    }
}

#[tokio::test]
async fn pre_receipt_handoff_refuses_unproven_or_changed_identity() {
    let mut cases = vec![Case::LostUpdateReceipt];
    for field in [
        "id",
        "number",
        "repository",
        "baseRefName",
        "headRefName",
        "headRefOid",
    ] {
        cases.push(Case::MutationIdentity(field));
    }
    for field in [
        "id",
        "number",
        "repository",
        "baseRefName",
        "headRefName",
        "headRefOid",
    ] {
        cases.push(Case::ObservedIdentity(field));
    }
    for case in cases {
        let fixture = Fixture::new(case).await;
        let error = fixture
            .interrupt(Err(NodeRunnerError::DriverDetail(
                "original failure test-token".into(),
            )))
            .await
            .unwrap_err();
        let text = error.to_string();
        assert!(
            text.contains("Cannot confirm safe merge withdrawal"),
            "{case:?}: {text}"
        );
        assert!(text.contains("Original delivery result"));
        assert!(!text.contains("test-token"));
        assert!(
            !fixture
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|call| call == "disable" || call == "dequeue"),
            "{case:?}"
        );
    }
}

#[tokio::test]
async fn pre_receipt_handoff_refuses_persistent_live_intent() {
    let fixture = Fixture::new(Case::Live).await;
    let error = fixture
        .interrupt(Err(NodeRunnerError::Cancelled))
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Cannot confirm safe merge withdrawal")
    );
    assert!(error.to_string().contains(&fixture.updated.head_revision));
    assert_eq!(
        fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| *call == "disable")
            .count(),
        1
    );
}

#[tokio::test]
async fn pre_receipt_handoff_never_delivers_an_unadopted_merged_head() {
    let fixture = Fixture::new(Case::Merged).await;
    assert_eq!(
        fixture.interrupt(Err(NodeRunnerError::Cancelled)).await,
        Err(NodeRunnerError::Cancelled)
    );
    assert!(
        !fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|call| call == "disable" || call == "dequeue")
    );
}
