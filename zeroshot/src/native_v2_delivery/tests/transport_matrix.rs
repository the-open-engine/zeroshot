//! Independent remote and authenticated smart-HTTP Git; policy responses remain deterministic.
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use super::*;

use super::super::transport_http::HttpGit;

#[path = "transport_matrix_repository.rs"]
mod matrix_repository;

const RUN: &str = "http-transport-matrix";

fn commit_file(directory: &Path, path: &str, text: &str) -> String {
    fs::write(directory.join(path), text).assert_value();
    git(directory, &["add", path]);
    git(
        directory,
        &[
            "-c",
            "user.name=Transport Test",
            "-c",
            "user.email=transport@example.invalid",
            "commit",
            "--no-verify",
            "-m",
            path,
        ],
    );
    git_output(directory, &["rev-parse", "HEAD"])
}

fn reference(remote: &Path, branch: &str) -> Option<String> {
    let output = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(remote)
        .args(["rev-parse", "--verify", &format!("refs/heads/{branch}")])
        .output()
        .assert_value();
    output.status.success().then(|| {
        String::from_utf8(output.stdout)
            .assert_value()
            .trim()
            .to_owned()
    })
}

fn contains_object(workspace: &Path, revision: &str) -> bool {
    Command::new("/usr/bin/git")
        .arg("-C")
        .arg(workspace)
        .args(["cat-file", "-e", &format!("{revision}^{{commit}}")])
        .output()
        .assert_value()
        .status
        .success()
}

fn authority(repo: &TempRepo, server: &HttpGit) -> GhCliDeliveryAuthority {
    let program = server.git_program(repo);
    GhCliDeliveryAuthority::new(GhCliAuthorityConfig {
        git_identity: None,
        git_program: program.clone(),
        gh_program: program,
        home_directory: repo.root.path().to_owned(),
        api_deadline: Duration::from_secs(10),
        push_deadline: Duration::from_secs(10),
    })
}

fn push_request(repo: &TempRepo, revision: String) -> SourcePushRequest {
    SourcePushRequest {
        workspace: repo.workspace.clone(),
        target: target(repo),
        head_branch: delivery_head_branch(&RunId::new(RUN)),
        head_revision: revision,
    }
}

async fn push_successfully(repo: &TempRepo, server: &HttpGit, request: &SourcePushRequest) {
    authority(repo, server)
        .push_branch(request, SourceDeliveryCredential::token("test-token"))
        .await
        .assert_value();
    assert_eq!(
        reference(&repo.remote, &request.head_branch),
        Some(request.head_revision.clone())
    );
}

fn publish_reviewed_candidate(repo: &TempRepo) -> SourceReviewReceipt {
    let candidate = commit_file(&repo.workspace, "result.txt", "reviewed\n");
    let branch = delivery_head_branch(&RunId::new(RUN));
    git(
        &repo.workspace,
        &[
            "push",
            "origin",
            &format!("{candidate}:refs/heads/{branch}"),
        ],
    );
    SourceReviewReceipt {
        review_id: "17".to_owned(),
        repository: "acme/project".to_owned(),
        target_branch: "main".to_owned(),
        head_branch: branch,
        head_revision: candidate,
    }
}

#[tokio::test]
async fn http_push_uses_reviewed_sha_even_when_workspace_head_advances() {
    let repo = TempRepo::delivery();
    let candidate = commit_file(&repo.workspace, "result.txt", "reviewed\n");
    let request = push_request(&repo, candidate.clone());
    let later = commit_file(&repo.workspace, "later.txt", "unreviewed\n");
    let server = HttpGit::start(&repo.remote);

    push_successfully(&repo, &server, &request).await;

    assert_ne!(
        reference(&repo.remote, &request.head_branch),
        Some(later.clone())
    );
    assert_eq!(git_output(&repo.workspace, &["rev-parse", "HEAD"]), later);
    assert!(server.faults.accepted.load(Ordering::SeqCst) >= 2);
    assert_eq!(server.faults.denied.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn http_accepted_push_with_lost_response_is_confirmed_from_remote_ref() {
    let repo = TempRepo::delivery();
    let candidate = commit_file(&repo.workspace, "result.txt", "delivered\n");
    let request = push_request(&repo, candidate.clone());
    let server = HttpGit::start(&repo.remote);
    server
        .faults
        .drop_push_response_once
        .store(true, Ordering::SeqCst);

    push_successfully(&repo, &server, &request).await;

    assert_eq!(server.faults.dropped_responses.load(Ordering::SeqCst), 1);
    assert_eq!(server.faults.receive_packs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn http_rejected_credential_is_an_authentication_error_and_cannot_create_a_ref() {
    let repo = TempRepo::delivery();
    let candidate = commit_file(&repo.workspace, "result.txt", "delivered\n");
    let request = push_request(&repo, candidate);
    let server = HttpGit::start(&repo.remote);
    server
        .faults
        .require_refreshed
        .store(true, Ordering::SeqCst);

    let failure = authority(&repo, &server)
        .push_branch(&request, SourceDeliveryCredential::token("test-token"))
        .await
        .expect_err("expired credential must fail");

    assert!(failure.authentication_failed(), "{failure}");
    assert!(server.faults.denied.load(Ordering::SeqCst) > 0);
    assert_eq!(server.faults.receive_packs.load(Ordering::SeqCst), 0);
    assert_eq!(reference(&repo.remote, &request.head_branch), None);
}

#[derive(Clone, Copy, PartialEq)]
enum Update {
    None,
    Known,
    LostResponse,
}

struct TransportAuthority {
    concrete: GhCliDeliveryAuthority,
    remote: PathBuf,
    faults: Arc<transport_http::TransportFaults>,
    review: Mutex<Option<SourceReviewReceipt>>,
    update: Update,
    updated: AtomicBool,
    expire_during_update: AtomicBool,
    expire_before_push: AtomicBool,
    reject_expired_push: AtomicBool,
    reject_review: AtomicBool,
    merged: AtomicBool,
    updates: AtomicUsize,
    synchronizations: AtomicUsize,
    pushes: AtomicUsize,
}

impl TransportAuthority {
    fn new(repo: &TempRepo, server: &HttpGit, update: Update) -> Self {
        Self {
            concrete: authority(repo, server),
            remote: repo.remote.clone(),
            faults: server.faults.clone(),
            review: Mutex::new(None),
            update,
            updated: AtomicBool::new(false),
            expire_during_update: AtomicBool::new(false),
            expire_before_push: AtomicBool::new(false),
            reject_expired_push: AtomicBool::new(false),
            reject_review: AtomicBool::new(false),
            merged: AtomicBool::new(false),
            updates: AtomicUsize::new(0),
            synchronizations: AtomicUsize::new(0),
            pushes: AtomicUsize::new(0),
        }
    }

    fn advance_remote(
        &self,
        workspace: &Path,
        review: &SourceReviewReceipt,
    ) -> SourceReviewReceipt {
        let writer = self.remote.parent().assert_value().join("remote-writer");
        git(
            self.remote.parent().assert_value(),
            &[
                "clone",
                self.remote.to_str().assert_value(),
                writer.to_str().assert_value(),
            ],
        );
        git(&writer, &["checkout", &review.head_branch]);
        let revision = commit_file(&writer, "remote.txt", "server-side update\n");
        git(&writer, &["push", "origin", &review.head_branch]);
        assert!(
            !contains_object(workspace, &revision),
            "remote update must not create worker objects"
        );
        assert_eq!(
            git_output(workspace, &["rev-parse", "HEAD"]),
            review.head_revision
        );
        let mut updated = review.clone();
        updated.head_revision = revision;
        *self.review.lock().assert_value() = Some(updated.clone());
        updated
    }
}

#[async_trait]
impl SourceDeliveryAuthority for TransportAuthority {
    fn forge_credential_field(&self) -> Option<&'static str> {
        self.concrete.forge_credential_field()
    }
    async fn observe_delivery(
        &self,
        request: SourceDeliveryRead<'_>,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceDeliverySnapshot, SourceDeliveryError> {
        let head_revision = reference(&self.remote, request.head_branch);
        let review = self.review.lock().assert_value().clone().map(|mut review| {
            if let Some(head) = &head_revision {
                review.head_revision.clone_from(head);
            }
            review.observation(SourceReviewState::Open {
                checks: SourceChecks::Passed,
            })
        });
        Ok(SourceDeliverySnapshot {
            review,
            head_revision,
        })
    }

    async fn observe_review_base(
        &self,
        workspace: &std::path::Path,
        target: &DeliveryTarget,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<Option<String>, SourceDeliveryError> {
        self.concrete
            .observe_review_base(workspace, target, credential)
            .await
    }

    async fn reconcile_delivery_head(
        &self,
        request: SourceHeadReconciliation<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReconciliationOutcome, SourceDeliveryError> {
        self.concrete
            .reconcile_delivery_head(request, credential)
            .await
    }

    async fn push_branch(
        &self,
        request: &SourcePushRequest,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        self.pushes.fetch_add(1, Ordering::SeqCst);
        if self.expire_before_push.swap(false, Ordering::SeqCst) {
            self.faults.require_refreshed.store(true, Ordering::SeqCst);
            self.faults.reject_all_credentials.store(
                self.reject_expired_push.load(Ordering::SeqCst),
                Ordering::SeqCst,
            );
        }
        self.concrete.push_branch(request, credential).await
    }

    async fn open_or_update_review(
        &self,
        request: &SourceReviewRequest,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewReceipt, SourceDeliveryError> {
        if self.reject_review.load(Ordering::SeqCst) {
            return Err(SourceDeliveryError::api(
                Some(400),
                "review creation refused",
            ));
        }
        assert_eq!(
            reference(&self.remote, &request.head_branch),
            Some(request.head_revision.clone())
        );
        let review = SourceReviewReceipt {
            review_id: "17".to_owned(),
            repository: request.target.repository.clone(),
            target_branch: request.target.target_branch.clone(),
            head_branch: request.head_branch.clone(),
            head_revision: reference(&self.remote, &request.head_branch).assert_value(),
        };
        *self.review.lock().assert_value() = Some(review.clone());
        Ok(review)
    }

    async fn inspect_review(
        &self,
        review: &SourceReviewReceipt,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceReviewObservation, SourceDeliveryError> {
        let state = if self.merged.load(Ordering::SeqCst) {
            SourceReviewState::Merged {
                merge_revision: review.head_revision.clone(),
            }
        } else {
            SourceReviewState::Open {
                checks: SourceChecks::Passed,
            }
        };
        assert_eq!(
            reference(&self.remote, &review.head_branch),
            Some(review.head_revision.clone())
        );
        Ok(review.observation(state))
    }

    async fn request_merge(
        &self,
        _review: &SourceReviewReceipt,
        _credential: SourceDeliveryCredential<'_>,
        _checkpoint: &dyn crate::source_code_provider::SourceReviewCheckpoint,
    ) -> Result<SourceMergeRequestOutcome, SourceDeliveryError> {
        if self.update != Update::None && !self.updated.load(Ordering::SeqCst) {
            return Ok(SourceMergeRequestOutcome::HeadUpdateRequired);
        }
        self.merged.store(true, Ordering::SeqCst);
        Ok(SourceMergeRequestOutcome::Accepted)
    }

    async fn update_review_head(
        &self,
        workspace: &Path,
        review: &SourceReviewReceipt,
        _credential: SourceDeliveryCredential<'_>,
    ) -> Result<SourceHeadUpdateOutcome, SourceDeliveryError> {
        assert_eq!(
            self.updates.fetch_add(1, Ordering::SeqCst),
            0,
            "accepted update must not be repeated"
        );
        let updated = self.advance_remote(workspace, review);
        self.updated.store(true, Ordering::SeqCst);
        if self.expire_during_update.load(Ordering::SeqCst) {
            self.faults.require_refreshed.store(true, Ordering::SeqCst);
        }
        self.faults.fail_fetch_once.store(true, Ordering::SeqCst);
        if self.update == Update::LostResponse {
            return Err(SourceDeliveryError::api(
                Some(502),
                "update response lost after server commit",
            ));
        }
        Ok(SourceHeadUpdateOutcome::Updated(updated))
    }

    async fn synchronize_review_head(
        &self,
        request: SourceHeadSynchronization<'_>,
        credential: SourceDeliveryCredential<'_>,
    ) -> Result<(), SourceDeliveryError> {
        self.synchronizations.fetch_add(1, Ordering::SeqCst);
        self.concrete
            .synchronize_review_head(request, credential)
            .await
    }
}

fn adapter(repo: &TempRepo, authority: Arc<TransportAuthority>) -> Arc<NativeV2DeliveryAdapter> {
    retained_adapter(
        repo,
        authority,
        DeliveryPollPolicy::new(5, Duration::from_millis(1)).assert_value(),
        DeliveryLineage::original(RUN),
    )
}

fn adopting_adapter(
    repo: &TempRepo,
    authority: Arc<TransportAuthority>,
) -> Arc<NativeV2DeliveryAdapter> {
    retained_adapter(
        repo,
        authority,
        DeliveryPollPolicy::new(5, Duration::from_millis(1)).assert_value(),
        DeliveryLineage::resumed(RUN),
    )
}

async fn execute(
    repo: &TempRepo,
    adapter: Arc<NativeV2DeliveryAdapter>,
    refresh: bool,
) -> DeliveryExecution {
    execute_mode(repo, adapter, refresh, DeliveryMode::Merge).await
}

async fn execute_mode(
    repo: &TempRepo,
    adapter: Arc<NativeV2DeliveryAdapter>,
    refresh: bool,
    mode: DeliveryMode,
) -> DeliveryExecution {
    let binding = delivery_runtime_binding(repo, mode).await;
    let request = DeliveryRunRequest {
        repo,
        attempts: 5,
        mode,
        run_id: RUN,
        refresh: refresh.then(|| {
            Arc::new(RefreshedDeliveryEnvironment { binding })
                as Arc<dyn crate::native_v2_runner::RuntimeEnvironmentRefresh>
        }),
    };
    // A progress bound, not a timing assertion: contained delivery confines the workspace's
    // Git configuration before each command, which adds processes under parallel test load.
    tokio::time::timeout(Duration::from_secs(60), run_with_adapter(request, adapter))
        .await
        .assert_value_with("transport delivery must make bounded progress")
}

#[tokio::test]
async fn http_expired_push_credential_refreshes_or_stops_without_graph_repair() {
    for (refresh, permanently_denied, trusted_static) in [
        (false, false, false),
        (false, false, true),
        (true, false, false),
        (true, true, false),
    ] {
        let repo = TempRepo::delivery();
        let server = HttpGit::start(&repo.remote);
        let authority = Arc::new(TransportAuthority::new(&repo, &server, Update::None));
        authority.expire_before_push.store(true, Ordering::SeqCst);
        authority
            .reject_expired_push
            .store(permanently_denied, Ordering::SeqCst);

        let delivery = adapter(&repo, authority.clone());
        let delivery = if trusted_static {
            Arc::new(
                Arc::unwrap_or_clone(delivery)
                    .with_trusted_github_token(Some(Arc::from("test-token"))),
            )
        } else {
            delivery
        };
        let execution = execute(&repo, delivery, refresh).await;

        assert!(server.faults.denied.load(Ordering::SeqCst) > 0);
        assert_eq!(
            authority.pushes.load(Ordering::SeqCst),
            1 + usize::from(refresh)
        );
        if refresh && !permanently_denied {
            assert_delivery_signal(&execution.outcome, DELIVERY_MERGED_LABEL);
            assert!(server.faults.accepted.load(Ordering::SeqCst) > 0);
            assert_eq!(server.faults.receive_packs.load(Ordering::SeqCst), 1);
        } else {
            assert_eq!(execution.outcome, WorkerOutcome::authentication_refusal());
            assert_eq!(
                reference(&repo.remote, &delivery_head_branch(&RunId::new(RUN))),
                None
            );
        }
    }
}

async fn updated_delivery(
    update: Update,
    refresh: bool,
) -> (
    TempRepo,
    HttpGit,
    Arc<TransportAuthority>,
    DeliveryExecution,
) {
    let repo = TempRepo::delivery();
    let server = HttpGit::start(&repo.remote);
    let authority = Arc::new(TransportAuthority::new(&repo, &server, update));
    authority
        .expire_during_update
        .store(refresh, Ordering::SeqCst);
    let execution = execute(&repo, adapter(&repo, authority.clone()), refresh).await;
    assert_eq!(server.faults.fetch_failures.load(Ordering::SeqCst), 1);
    assert_eq!(authority.updates.load(Ordering::SeqCst), 1);
    assert_eq!(
        fs::read_to_string(repo.workspace.join("remote.txt")).assert_value(),
        "server-side update\n"
    );
    (repo, server, authority, execution)
}

#[tokio::test]
async fn http_known_remote_update_retries_real_fetch_then_requests_review_of_new_tree() {
    for refresh in [false, true] {
        let (repo, server, authority, execution) = updated_delivery(Update::Known, refresh).await;

        assert_delivery_signal(&execution.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
        assert_eq!(
            authority.synchronizations.load(Ordering::SeqCst),
            2 + usize::from(refresh)
        );
        assert_eq!(server.faults.denied.load(Ordering::SeqCst) > 0, refresh);
        assert_eq!(
            git_output(&repo.workspace, &["rev-parse", "HEAD"]),
            reference(&repo.remote, &delivery_head_branch(&RunId::new(RUN))).assert_value()
        );
    }
}

#[tokio::test]
async fn http_lost_update_receipt_fetches_remote_head_and_requires_existing_work_loop() {
    let (repo, _server, authority, execution) = updated_delivery(Update::LostResponse, false).await;

    assert_delivery_signal(&execution.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    assert_eq!(authority.pushes.load(Ordering::SeqCst), 1);
    assert_eq!(authority.updates.load(Ordering::SeqCst), 1);
    assert_eq!(
        git_output(&repo.workspace, &["rev-parse", "HEAD"]),
        reference(&repo.remote, &delivery_head_branch(&RunId::new(RUN))).assert_value()
    );
    assert!(!authority.merged.load(Ordering::SeqCst));
    assert!(
        outcome_diagnostic(&execution.outcome).contains("update response lost after server commit")
    );
}

#[tokio::test]
async fn fresh_resumed_adapter_reconciles_a_remote_descendant_before_delivery() {
    let repo = TempRepo::delivery();
    let published = publish_reviewed_candidate(&repo);
    let server = HttpGit::start(&repo.remote);
    let authority = Arc::new(TransportAuthority::new(&repo, &server, Update::None));
    let observed = authority.advance_remote(&repo.workspace, &published);

    let execution = execute(&repo, adopting_adapter(&repo, authority.clone()), false).await;

    assert_delivery_signal(&execution.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    assert_eq!(
        git_output(&repo.workspace, &["rev-parse", "HEAD"]),
        observed.head_revision
    );
    assert_eq!(authority.pushes.load(Ordering::SeqCst), 0);
    assert!(!authority.merged.load(Ordering::SeqCst));
}

#[tokio::test]
async fn http_remote_update_preserves_dirty_repairs_without_reusing_old_approval() {
    let repo = TempRepo::delivery();
    let published = publish_reviewed_candidate(&repo);
    let server = HttpGit::start(&repo.remote);
    let authority = TransportAuthority::new(&repo, &server, Update::Known);
    let observed = authority.advance_remote(&repo.workspace, &published);
    let repair = commit_file(&repo.workspace, "repair.txt", "committed repair\n");
    fs::write(repo.workspace.join("dirty.txt"), "uncommitted repair\n").assert_value();

    let result = authority
        .reconcile_delivery_head(
            SourceHeadReconciliation {
                require_fast_forward: false,
                workspace: &repo.workspace,
                published: &published,
                observed: &observed,
                commit_message: "Preserve local repair",
                authorized_update: true,
                adopting_existing: false,
            },
            SourceDeliveryCredential::token("test-token"),
        )
        .await
        .assert_value();

    assert!(
        matches!(result, SourceReconciliationOutcome::NeedsWork(_)),
        "{result:?}"
    );
    git(
        &repo.workspace,
        &["merge-base", "--is-ancestor", &repair, "HEAD"],
    );
    git(
        &repo.workspace,
        &[
            "merge-base",
            "--is-ancestor",
            &observed.head_revision,
            "HEAD",
        ],
    );
    assert_eq!(
        fs::read_to_string(repo.workspace.join("dirty.txt")).assert_value(),
        "uncommitted repair\n"
    );
    assert_eq!(
        reference(&repo.remote, &published.head_branch),
        Some(observed.head_revision)
    );
    assert_eq!(server.faults.receive_packs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn resumed_delivery_checkpoint_reuses_the_identical_complete_candidate() {
    resumed_candidate(&TempRepo::delivery(), false, false).await;
}

#[tokio::test]
async fn resumed_delivery_checkpoint_preserves_different_candidate_content() {
    resumed_candidate(&TempRepo::delivery(), true, false).await;
}

#[tokio::test]
async fn resumed_local_delivery_reuses_the_identical_complete_candidate_without_rewriting_history()
{
    resumed_candidate(&TempRepo::delivery(), false, true).await;
}

#[tokio::test]
async fn resumed_local_delivery_refuses_a_different_candidate_behind_the_remote_without_repair() {
    resumed_candidate(&TempRepo::delivery(), true, true).await;
}

async fn resumed_candidate(repo: &TempRepo, different: bool, local: bool) {
    let branch = if local {
        git(&repo.workspace, &["checkout", "-b", "feature/resumed"]);
        "feature/resumed".to_owned()
    } else {
        delivery_head_branch(&RunId::new(RUN))
    };
    let base = git_output(&repo.workspace, &["rev-parse", "HEAD"]);
    fs::write(repo.workspace.join("staged.txt"), "staged\n").assert_value();
    git(&repo.workspace, &["add", "staged.txt"]);
    fs::write(repo.workspace.join("README.md"), "restored edit\n").assert_value();
    fs::write(repo.workspace.join("result.txt"), "untracked\n").assert_value();
    git(&repo.workspace, &["add", "--all"]);
    git(
        &repo.workspace,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            "published candidate",
        ],
    );
    let published = git_output(&repo.workspace, &["rev-parse", "HEAD"]);
    git(
        &repo.workspace,
        &[
            "push",
            "origin",
            &format!("{published}:refs/heads/{branch}"),
        ],
    );
    git(&repo.workspace, &["reset", "--mixed", &base]);
    git(&repo.workspace, &["add", "staged.txt"]);
    fs::write(repo.workspace.join(".git/info/exclude"), "ignored.txt\n").assert_value();
    fs::write(repo.workspace.join("ignored.txt"), "private\n").assert_value();
    if different {
        fs::write(repo.workspace.join("extra.txt"), "preserve\n").assert_value();
    }
    let before = git_output(&repo.workspace, &["status", "--porcelain"]);
    assert!(
        before.contains("A  staged.txt") && before.contains("?? result.txt"),
        "{before}"
    );
    let server = HttpGit::start(&repo.remote);
    let authority = Arc::new(TransportAuthority::new(repo, &server, Update::None));
    let delivery = if local {
        Arc::new(NativeV2DeliveryAdapter::new(
            NativeV2DeliveryConfig {
                local_branch: Some(branch.clone()),
                delivery_run_id: RunId::new(RUN),
                adopt_existing_delivery: true,
                git_identity: None,
                commit_identity: None,
                commit_co_author: None,
                workspace: repo.workspace.clone(),
                git_program: "/usr/bin/git".into(),
                target: target(repo),
                poll: DeliveryPollPolicy::new(5, Duration::from_millis(1)).assert_value(),
            },
            authority.clone(),
        ))
    } else {
        adopting_adapter(repo, authority.clone())
    };
    let execution = execute(repo, delivery, false).await;
    if local {
        assert_eq!(
            git_output(&repo.workspace, &["symbolic-ref", "--short", "HEAD"]),
            branch
        );
    }
    if local && different {
        assert_eq!(
            execution.outcome,
            WorkerOutcome::declared_failure(WorkerErrorCode::Refusal)
        );
        assert!(
            execution
                .output
                .iter()
                .any(|record| record.text.contains(&branch))
        );
        assert_eq!(git_output(&repo.workspace, &["rev-parse", "HEAD"]), base);
    } else {
        assert_delivery_signal(
            &execution.outcome,
            if different {
                DELIVERY_REPAIR_REQUIRED_LABEL
            } else {
                DELIVERY_MERGED_LABEL
            },
        );
    }
    assert_eq!(reference(&repo.remote, &branch), Some(published.clone()));
    assert_eq!(
        authority.pushes.load(Ordering::SeqCst),
        usize::from(!different)
    );
    assert_eq!(authority.merged.load(Ordering::SeqCst), !different);
    assert_eq!(
        fs::read_to_string(repo.workspace.join("ignored.txt")).assert_value(),
        "private\n"
    );
    assert_eq!(
        fs::read_to_string(repo.workspace.join("result.txt")).assert_value(),
        "untracked\n"
    );
    assert_eq!(
        fs::read_to_string(repo.workspace.join("README.md")).assert_value(),
        "restored edit\n"
    );
    if different {
        assert_eq!(
            fs::read_to_string(repo.workspace.join("extra.txt")).assert_value(),
            "preserve\n"
        );
    } else {
        assert_eq!(
            git_output(&repo.workspace, &["rev-parse", "HEAD"]),
            published
        );
        assert!(git_output(&repo.workspace, &["status", "--porcelain"]).is_empty());
    }
}

#[tokio::test]
async fn resumed_delivery_checkpoint_preserves_a_pending_merge() {
    let repo = TempRepo::delivery();
    let base = git_output(&repo.workspace, &["rev-parse", "HEAD"]);
    let published = publish_reviewed_candidate(&repo);
    git(&repo.workspace, &["reset", "--hard", &base]);
    git(
        &repo.workspace,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "merge",
            "--no-ff",
            "--no-commit",
            &published.head_revision,
        ],
    );
    assert_eq!(
        git_output(&repo.workspace, &["rev-parse", "MERGE_HEAD"]),
        published.head_revision
    );
    let server = HttpGit::start(&repo.remote);
    let outcome = authority(&repo, &server)
        .reconcile_delivery_head(
            SourceHeadReconciliation {
                require_fast_forward: false,
                workspace: &repo.workspace,
                published: &published,
                observed: &published,
                commit_message: "Preserve pending merge",
                authorized_update: false,
                adopting_existing: true,
            },
            SourceDeliveryCredential::token("test-token"),
        )
        .await
        .assert_value();
    assert!(
        matches!(outcome, SourceReconciliationOutcome::NeedsWork(_)),
        "{outcome:?}"
    );
    assert_eq!(
        git_output(&repo.workspace, &["show", "-s", "--format=%P", "HEAD"]),
        format!("{base} {}", published.head_revision)
    );
    assert!(git_output(&repo.workspace, &["status", "--porcelain"]).is_empty());
    assert_eq!(
        reference(&repo.remote, &published.head_branch),
        Some(published.head_revision)
    );
}

#[tokio::test]
async fn resumed_delivery_checkpoint_preserves_nonstageable_submodule_contents() {
    let repo = TempRepo::delivery();
    let source = TempRepo::candidate();
    git(
        &repo.workspace,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            source.workspace.to_str().assert_value(),
            "dependency",
        ],
    );
    commit_file(
        &repo.workspace,
        "dependency-note.txt",
        "registered dependency\n",
    );
    git(
        &repo.workspace,
        &["config", "submodule.dependency.ignore", "all"],
    );
    let dependency = repo.workspace.join("dependency");
    fs::write(dependency.join("README.md"), "pre-existing child edit\n").assert_value();
    fs::write(
        dependency.join("scratch.txt"),
        "pre-existing child scratch\n",
    )
    .assert_value();

    resumed_candidate(&repo, false, false).await;

    assert_eq!(
        fs::read_to_string(dependency.join("README.md")).assert_value(),
        "pre-existing child edit\n"
    );
    assert_eq!(
        fs::read_to_string(dependency.join("scratch.txt")).assert_value(),
        "pre-existing child scratch\n"
    );
}

/// Declines only managed run-branch updates, printing `reason` on stderr as a forge's
/// server-side check does; `$ref` expands to the declined ref. GitLab enforces protected
/// branches in its pre-receive hook, so clients receive exactly this `remote:` text with
/// `[remote rejected] (pre-receive hook declined)`.
fn decline_run_branch_pushes(remote: &Path, reason: &[&str]) {
    let mut hook = String::from(
        "#!/bin/sh\nwhile read old new ref; do\n  case \"$ref\" in\n    refs/heads/zeroshot/*)\n",
    );
    for line in reason {
        hook.push_str(&format!("      printf '%s\\n' \"{line}\" >&2\n"));
    }
    hook.push_str("      exit 1 ;;\n  esac\ndone\n");
    write_executable(&remote.join("hooks"), "pre-receive", &hook);
}

#[tokio::test]
async fn definitive_protected_branch_push_rejection_is_a_resumable_refusal() {
    for (reason, evidence) in [
        (
            &["GitLab: You are not allowed to push code to protected branches on this project."][..],
            "You are not allowed to push code to protected branches on this project.",
        ),
        (
            &[
                "error: GH006: Protected branch update failed for $ref.",
                "error: Changes must be made through a pull request.",
            ][..],
            "GH006: Protected branch update failed",
        ),
    ] {
        let repo = TempRepo::delivery();
        let server = HttpGit::start(&repo.remote);
        let authority = Arc::new(TransportAuthority::new(&repo, &server, Update::None));
        let branch = delivery_head_branch(&RunId::new(RUN));
        decline_run_branch_pushes(&repo.remote, reason);

        let refused = execute(&repo, adapter(&repo, authority.clone()), false).await;

        assert_eq!(
            refused.outcome,
            WorkerOutcome::policy_refusal(),
            "{evidence}: {:?}",
            refused.outcome
        );
        assert_eq!(authority.pushes.load(Ordering::SeqCst), 1);
        assert_eq!(server.faults.receive_packs.load(Ordering::SeqCst), 1);
        assert_eq!(reference(&repo.remote, &branch), None);
        assert!(
            refused
                .output
                .iter()
                .any(|output| output.text.contains(&branch) && output.text.contains(evidence)),
            "refusal must name {branch} and the server reason"
        );
        assert!(
            refused
                .output
                .iter()
                .all(|output| !output.text.contains("test-token"))
        );

        fs::remove_file(repo.remote.join("hooks/pre-receive")).assert_value();
        let resumed = execute(&repo, adopting_adapter(&repo, authority.clone()), false).await;

        assert_delivery_signal(&resumed.outcome, DELIVERY_MERGED_LABEL);
        assert_eq!(
            git_output(&repo.remote, &["show", &format!("{branch}:result.txt")]),
            "delivered"
        );
    }
}

#[tokio::test]
async fn generic_pre_receive_rejection_still_reaches_the_repair_loop() {
    let repo = TempRepo::delivery();
    let server = HttpGit::start(&repo.remote);
    let authority = Arc::new(TransportAuthority::new(&repo, &server, Update::None));
    decline_run_branch_pushes(
        &repo.remote,
        &["pre-receive hook declined: $ref is protected"],
    );

    let execution = execute(&repo, adapter(&repo, authority.clone()), false).await;

    assert_delivery_signal(&execution.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    assert!(outcome_diagnostic(&execution.outcome).contains("is protected"));
    assert_eq!(authority.pushes.load(Ordering::SeqCst), 1);
    assert_eq!(
        reference(&repo.remote, &delivery_head_branch(&RunId::new(RUN))),
        None
    );
}

#[tokio::test]
async fn repeated_push_rejection_refuses_and_resume_publishes_the_retained_candidate() {
    for (mode, delivered) in [
        (DeliveryMode::Push, DELIVERY_PUSHED_LABEL),
        (DeliveryMode::PullRequestV2, DELIVERY_READY_LABEL),
        (DeliveryMode::MergeV3, DELIVERY_MERGED_LABEL),
    ] {
        let repo = TempRepo::delivery();
        let server = HttpGit::start(&repo.remote);
        let authority = Arc::new(TransportAuthority::new(&repo, &server, Update::None));
        let delivery = adapter(&repo, authority.clone());
        decline_run_branch_pushes(&repo.remote, &["request one: test-token"]);

        let first = execute_mode(&repo, delivery.clone(), false, mode).await;
        assert_delivery_signal(&first.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
        let revision = git_output(&repo.workspace, &["rev-parse", "HEAD"]);
        let branch = delivery_head_branch(&RunId::new(RUN));
        decline_run_branch_pushes(&repo.remote, &["request two: test-token"]);

        let second = execute_mode(&repo, delivery, false, mode).await;
        assert_eq!(
            second.outcome,
            WorkerOutcome::declared_failure(WorkerErrorCode::Refusal)
        );
        let output = second
            .output
            .iter()
            .map(|record| record.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        for expected in [
            &branch,
            &revision,
            "pre-receive hook declined",
            "preserved",
            "resume",
        ] {
            assert!(output.contains(expected), "missing {expected}: {output}");
        }
        assert!(!output.contains("test-token"));
        assert_eq!(authority.pushes.load(Ordering::SeqCst), 2);
        assert_eq!(reference(&repo.remote, &branch), None);
        assert_eq!(
            git_output(&repo.workspace, &["rev-parse", "HEAD"]),
            revision
        );

        let resumed_delivery = adopting_adapter(&repo, authority.clone());
        let first_resumed = execute_mode(&repo, resumed_delivery.clone(), false, mode).await;
        assert_delivery_signal(&first_resumed.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
        fs::remove_file(repo.remote.join("hooks/pre-receive")).assert_value();
        let resumed = execute_mode(&repo, resumed_delivery, false, mode).await;
        assert_delivery_signal(&resumed.outcome, delivered);
        assert_eq!(reference(&repo.remote, &branch), Some(revision.clone()));
        assert_eq!(
            git_output(&repo.workspace, &["rev-parse", "HEAD"]),
            revision
        );
        assert_eq!(authority.pushes.load(Ordering::SeqCst), 4);
    }
}

#[tokio::test]
async fn repeated_push_rejection_with_followed_tags_refuses_the_branch() {
    let repo = TempRepo::delivery();
    let revision = commit_file(&repo.workspace, "result.txt", "reviewed\n");
    // Contained delivery removes `push.followTags` from workspace config, so the fixture adds it
    // to the authenticated push as command-scope configuration instead.
    fs::write(
        repo.workspace.join(".git/zeroshot-test-push-follow-tags"),
        "",
    )
    .assert_value();
    git(
        &repo.workspace,
        &[
            "-c",
            "user.name=Transport Test",
            "-c",
            "user.email=transport@example.invalid",
            "tag",
            "-a",
            "unpublished",
            "-m",
            "followed tag",
        ],
    );
    let server = HttpGit::start(&repo.remote);
    let authority = Arc::new(TransportAuthority::new(&repo, &server, Update::None));
    let delivery = adapter(&repo, authority.clone());
    decline_run_branch_pushes(&repo.remote, &["repairable content rule"]);

    let first = execute_mode(&repo, delivery.clone(), false, DeliveryMode::Push).await;
    assert_delivery_signal(&first.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    let diagnostic = outcome_diagnostic(&first.outcome);
    assert!(
        diagnostic.contains(":refs/tags/unpublished"),
        "{diagnostic}"
    );
    assert_eq!(
        diagnostic
            .lines()
            .filter(|line| line.starts_with("!\t"))
            .count(),
        2
    );

    let second = execute_mode(&repo, delivery, false, DeliveryMode::Push).await;
    assert_eq!(
        second.outcome,
        WorkerOutcome::declared_failure(WorkerErrorCode::Refusal)
    );
    assert_eq!(authority.pushes.load(Ordering::SeqCst), 2);
    assert_eq!(
        git_output(&repo.workspace, &["rev-parse", "HEAD"]),
        revision
    );

    fs::remove_file(repo.remote.join("hooks/pre-receive")).assert_value();
    let resumed = execute_mode(
        &repo,
        adopting_adapter(&repo, authority),
        false,
        DeliveryMode::Push,
    )
    .await;
    assert_delivery_signal(&resumed.outcome, DELIVERY_PUSHED_LABEL);
    assert_eq!(
        git_output(&repo.remote, &["rev-parse", "refs/tags/unpublished^{}"]),
        revision
    );
}

#[tokio::test]
async fn changed_revision_or_ref_status_reason_gets_a_new_repair_attempt() {
    let repo = TempRepo::delivery();
    let server = HttpGit::start(&repo.remote);
    let authority = Arc::new(TransportAuthority::new(&repo, &server, Update::None));
    let delivery = adapter(&repo, authority.clone());
    decline_run_branch_pushes(&repo.remote, &["repairable content rule"]);
    let first = execute(&repo, delivery.clone(), false).await;
    assert_delivery_signal(&first.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    let first_revision = git_output(&repo.workspace, &["rev-parse", "HEAD"]);

    fs::write(repo.workspace.join("repair.txt"), "content repair\n").assert_value();
    let changed = execute(&repo, delivery.clone(), false).await;
    assert_delivery_signal(&changed.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    let revision = git_output(&repo.workspace, &["rev-parse", "HEAD"]);
    assert_ne!(revision, first_revision);

    // An update hook yields `(hook declined)`, rather than `(pre-receive hook declined)`.
    fs::remove_file(repo.remote.join("hooks/pre-receive")).assert_value();
    write_executable(&repo.remote.join("hooks"), "update", "#!/bin/sh\nexit 1\n");
    let changed_reason = execute(&repo, delivery.clone(), false).await;
    assert_delivery_signal(&changed_reason.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    assert!(
        outcome_diagnostic(&changed_reason.outcome).contains("[remote rejected] (hook declined)")
    );
    assert_eq!(
        git_output(&repo.workspace, &["rev-parse", "HEAD"]),
        revision
    );

    let repeated = execute(&repo, delivery, false).await;
    assert_eq!(
        repeated.outcome,
        WorkerOutcome::declared_failure(WorkerErrorCode::Refusal)
    );
    assert_eq!(authority.pushes.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn confirmed_push_clears_rejection_even_when_review_creation_fails() {
    for lost_response in [false, true] {
        let repo = TempRepo::delivery();
        let server = HttpGit::start(&repo.remote);
        let authority = Arc::new(TransportAuthority::new(&repo, &server, Update::None));
        let delivery = adapter(&repo, authority.clone());
        decline_run_branch_pushes(&repo.remote, &["temporary content rule"]);
        let first = execute(&repo, delivery.clone(), false).await;
        assert_delivery_signal(&first.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
        let revision = git_output(&repo.workspace, &["rev-parse", "HEAD"]);
        let branch = delivery_head_branch(&RunId::new(RUN));

        fs::remove_file(repo.remote.join("hooks/pre-receive")).assert_value();
        authority.reject_review.store(true, Ordering::SeqCst);
        server
            .faults
            .drop_push_response_once
            .store(lost_response, Ordering::SeqCst);
        let published = execute(&repo, delivery.clone(), false).await;
        assert_eq!(
            published.outcome,
            WorkerOutcome::declared_failure(WorkerErrorCode::Crash)
        );
        assert_eq!(reference(&repo.remote, &branch), Some(revision.clone()));
        assert_eq!(
            server.faults.dropped_responses.load(Ordering::SeqCst),
            usize::from(lost_response)
        );

        // No review was bound: a new rejection of this same candidate must start fresh.
        git(
            &repo.remote,
            &["update-ref", "-d", &format!("refs/heads/{branch}")],
        );
        decline_run_branch_pushes(&repo.remote, &["temporary content rule"]);
        let rejected_again = execute(&repo, delivery, false).await;
        assert_delivery_signal(&rejected_again.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
        assert_eq!(
            git_output(&repo.workspace, &["rev-parse", "HEAD"]),
            revision
        );
        assert_eq!(authority.pushes.load(Ordering::SeqCst), 3);
    }
}
