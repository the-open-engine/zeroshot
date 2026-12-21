use super::*;
use openengine_cluster_testkit::assertions::AssertValue;

use super::local_contract_tests::contract_submission;
use crate::native_v2_candidate::test_support::TestDirectory;
use crate::v2_run_ledger::CreateRun;

fn backend(root: &Path) -> LocalCliBackend {
    LocalCliBackend::new(
        root.to_owned(),
        PathBuf::from("zeroshot"),
        root.to_owned(),
        PathBuf::from("git"),
    )
}

struct ResumeClaimFixture {
    _root: TestDirectory,
    backend: LocalCliBackend,
    run_id: RunId,
    successor_run_id: RunId,
    submission: RunSubmission,
    successor_storage: PathBuf,
}

fn resume_claim_fixture(name: &str, submission_key: &str) -> ResumeClaimFixture {
    let root = TestDirectory::new(name);
    let run_id = RunId::new("0199f33f-3b44-7d21-9000-000000000001");
    let successor_run_id = RunId::new("0199f33f-3b44-7d21-9000-000000000002");
    let backend = backend(root.path()).with_ready_timeout(Duration::ZERO);
    backend.create_run_storage(&run_id).assert_value();
    let submission = contract_submission(submission_key);
    backend
        .write_recovery_document(
            &run_id,
            &LocalRecoveryDocument {
                original_input: None,
                delivery_receipt: None,
                local_branch: None,
                invoking_workspace: None,
                request_digest: None,
                workspace_revision: None,
                submission: submission.clone(),
                workspace: root.child("workspace"),
                delivery_run_id: Some(run_id.clone()),
                resumed_from: None,
                successor_run_id: Some(successor_run_id.clone()),
                workspace_checkpoints_discarded: false,
                pending_restore: None,
            },
        )
        .assert_value();
    let successor_storage = backend.create_run_storage(&successor_run_id).assert_value();
    ResumeClaimFixture {
        _root: root,
        backend,
        run_id,
        successor_run_id,
        submission,
        successor_storage,
    }
}

#[test]
fn interrupted_resume_releases_the_workspace_claim_for_retry() {
    let root = TestDirectory::new("lr-claim");
    let run_id = RunId::new("0199f33f-3b44-7d21-9000-000000000001");
    std::fs::create_dir_all(root.child("runs").join(run_id.as_str())).assert_value();
    let backend = backend(root.path());

    let interrupted_process_claim = backend.claim_recovery_workspace(&run_id).assert_value();
    assert!(
        backend
            .recovery_workspace_claim_refusal(&run_id)
            .assert_value()
            .is_some()
    );

    drop(interrupted_process_claim);
    assert!(
        backend
            .recovery_workspace_claim_refusal(&run_id)
            .assert_value()
            .is_none()
    );
}

#[test]
fn stale_private_bootstraps_are_scavenged_without_touching_other_state() {
    let root = TestDirectory::new("stale-bootstrap");
    let run_id = RunId::new("0199f33f-3b44-7d21-9000-000000000001");
    let backend = backend(root.path());
    let storage = backend.create_run_storage(&run_id).assert_value();
    let bootstrap = storage.join(BOOTSTRAP_FILE);
    let retained = storage.join("retained-state");
    std::fs::write(&bootstrap, b"ambient-secret").assert_value();
    std::fs::write(&retained, b"keep").assert_value();

    backend
        .remove_stale_bootstraps(Duration::ZERO)
        .assert_value();

    assert!(!bootstrap.exists());
    assert!(retained.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn submission_scans_skip_unreadable_runs_and_keep_readable_matches() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = resume_claim_fixture("scan-permissions", "readable-submission");
    let ledger = SqliteRunLedger::open(
        fixture
            .backend
            .paths(&fixture.run_id)
            .assert_value()
            .ledger(),
    )
    .assert_value();
    ledger
        .create_or_get(CreateRun {
            run_id: fixture.run_id.clone(),
            submission_key: fixture.submission.submission_key.clone(),
            submission_digest: submission_digest(&fixture.submission).assert_value(),
            admitted: NativeV2Admission
                .admit(fixture.submission.clone())
                .await
                .assert_value(),
        })
        .await
        .assert_value();
    drop(ledger);
    let unreadable = RunId::new("0199f33f-3b44-7d21-9000-000000000000");
    let denied = fixture
        .backend
        .create_run_storage(&unreadable)
        .assert_value();
    let denied_bootstrap = denied.join(BOOTSTRAP_FILE);
    std::fs::write(&denied_bootstrap, b"keep").assert_value();
    let denied_ledger = denied.join("runs.sqlite3");
    let denied_recovery = denied.join(RECOVERY_FILE);
    for path in [&denied_ledger, &denied_recovery] {
        std::fs::write(path, b"unreadable").assert_value();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).assert_value();
    }
    let bootstrap = fixture
        .backend
        .run_storage(&fixture.run_id)
        .assert_value()
        .join(BOOTSTRAP_FILE);
    let permissions = std::fs::metadata(&denied).assert_value().permissions();
    let digest = submission_digest(&fixture.submission).assert_value();
    for mode in [0o000, 0o111] {
        std::fs::write(&bootstrap, b"stale").assert_value();
        std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(mode)).assert_value();
        let inaccessible = std::fs::read_dir(&denied)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied);
        let metadata_accessible = std::fs::symlink_metadata(&denied_ledger).is_ok();
        if !inaccessible {
            std::fs::set_permissions(&denied, permissions.clone()).assert_value();
            eprintln!("skipping: directory permissions are not enforced for this user");
            return;
        }

        // Restore permissions before assertions, including when either scan returns an error.
        let cleanup = fixture.backend.remove_stale_bootstraps(Duration::ZERO);
        let matching = fixture
            .backend
            .existing_submission(
                &fixture.submission.submission_key,
                &digest,
                &fixture._root.child("workspace"),
            )
            .await;
        std::fs::set_permissions(&denied, permissions.clone()).assert_value();

        assert_eq!(metadata_accessible, mode == 0o111);
        cleanup.expect("cleanup skips unreadable run storage");
        assert!(!bootstrap.exists());
        assert_eq!(std::fs::read(&denied_bootstrap).assert_value(), b"keep");
        assert_eq!(matching.unwrap(), Some(fixture.run_id.clone()));
    }
}

#[tokio::test]
async fn submission_scan_errors_name_the_failed_path() {
    let root = TestDirectory::new("scan-errors");
    let invalid_root = root.child("invalid\0");
    let invalid_backend = backend(&invalid_root);
    let backend = backend(root.path());
    let bootstrap = invalid_root.join(BOOTSTRAP_FILE);
    assert!(
        remove_stale_bootstrap(&bootstrap, Duration::ZERO)
            .unwrap_err()
            .to_string()
            .contains(&bootstrap.display().to_string())
    );

    let runs = invalid_root.join("runs");
    assert!(
        invalid_backend
            .remove_stale_bootstraps(Duration::ZERO)
            .unwrap_err()
            .to_string()
            .contains(&runs.display().to_string())
    );
    let id = RunId::new("0199f33f-3b44-7d21-9000-000000000001");
    let ledger = backend
        .create_run_storage(&id)
        .assert_value()
        .join("runs.sqlite3");
    let submission = contract_submission("scan-error");
    let digest = submission_digest(&submission).assert_value();
    // A corrupt ledger is still an error, rather than an unreadable run to skip.
    std::fs::write(&ledger, b"not sqlite").assert_value();
    assert!(
        backend
            .existing_submission(&submission.submission_key, &digest, root.path())
            .await
            .unwrap_err()
            .to_string()
            .contains(&ledger.display().to_string())
    );
}

#[tokio::test]
async fn interrupted_resume_with_empty_ledger_clears_the_successor_claim() {
    let fixture = resume_claim_fixture("lre", "interrupted-resume");
    drop(SqliteRunLedger::open(fixture.successor_storage.join("runs.sqlite3")).assert_value());

    fixture
        .backend
        .reconcile_local_resume_claim(&fixture.run_id, Duration::ZERO)
        .await
        .assert_value();

    assert!(!fixture.successor_storage.exists());
    assert_eq!(
        fixture
            .backend
            .read_recovery_document(&fixture.run_id)
            .assert_value()
            .successor_run_id,
        None
    );
}

#[tokio::test]
async fn interrupted_resume_with_a_durable_successor_keeps_the_claim() {
    let fixture = resume_claim_fixture("lrd", "durable-successor");
    let ledger =
        SqliteRunLedger::open(fixture.successor_storage.join("runs.sqlite3")).assert_value();
    let admitted = NativeV2Admission
        .admit(fixture.submission.clone())
        .await
        .assert_value();
    let digest = submission_digest(&fixture.submission).assert_value();
    ledger
        .create_or_get(CreateRun {
            run_id: fixture.successor_run_id.clone(),
            submission_key: fixture.submission.submission_key.clone(),
            submission_digest: digest,
            admitted,
        })
        .await
        .assert_value();
    drop(ledger);

    fixture
        .backend
        .reconcile_local_resume_claim(&fixture.run_id, Duration::ZERO)
        .await
        .assert_value();

    assert!(fixture.successor_storage.exists());
    assert_eq!(
        fixture
            .backend
            .read_recovery_document(&fixture.run_id)
            .assert_value()
            .successor_run_id,
        Some(fixture.successor_run_id)
    );
}

pub(super) async fn assert_inbox_show_during_successor_startup() {
    use crate::v2_run_ledger::{RunEvent, vector_event};
    use openengine_cluster_protocol::{
        NodeName, RequestState, RunRequest, RunSuspension, RunVectorContent,
    };

    for expired in [false, true] {
        let fixture = resume_claim_fixture("inbox-start", "inbox-source");
        std::fs::create_dir(fixture._root.child("workspace")).assert_value();
        let admitted = NativeV2Admission
            .admit(fixture.submission.clone())
            .await
            .assert_value();
        let create = |run: &RunId| CreateRun {
            run_id: run.clone(),
            submission_key: IdempotencyKey::new(run.as_str()).assert_value(),
            submission_digest: submission_digest(&fixture.submission).assert_value(),
            admitted: admitted.clone(),
        };
        let ledger = SqliteRunLedger::open(
            fixture
                .backend
                .paths(&fixture.run_id)
                .assert_value()
                .ledger(),
        )
        .assert_value();
        ledger
            .create_or_get(create(&fixture.run_id))
            .await
            .assert_value();
        let mut request: RunRequest = serde_json::from_value(serde_json::json!({
            "id":"approval-request", "text":"Approve?", "signals":{"decision":["approved"]},
            "output":{"kind":"record","fields":{}},
            "expiresAt": if expired { 1 } else { 16_725_225_600_000_i64 }
        }))
        .assert_value();
        let node = NodeName::new("approval").assert_value();
        let event = vector_event(
            &fixture.run_id,
            RunVectorContent::Request {
                artifacts: Default::default(),
                values: Default::default(),
                node: node.clone(),
                text: request.text.clone(),
                signals: request.signals.clone(),
                output: request.output.clone(),
                expires_at: request.expires_at,
            },
        )
        .assert_value();
        let RunEvent::Vector { vector } = &event else {
            unreachable!()
        };
        request.id = vector.id.clone();
        let suspension = RunSuspension::Request {
            node,
            created_at: vector.created_at,
            request: Box::new(request.clone()),
        };
        ledger
            .append(
                &fixture.run_id,
                vec![
                    RunEvent::RunStarted,
                    event,
                    RunEvent::Suspended { suspension },
                ],
            )
            .await
            .assert_value();
        let _claim = fixture
            .backend
            .claim_recovery_workspace(&fixture.run_id)
            .assert_value();
        let params = openengine_cluster_protocol::InboxShowParams::new(fixture.run_id.clone());
        let mut expected = crate::v2_run_ledger::inbox::show(
            &ledger,
            &fixture.run_id,
            crate::native_v2_runner::current_timestamp(),
        )
        .await
        .assert_value();
        assert_eq!(
            fixture
                .backend
                .inbox_show(None, params.clone())
                .await
                .assert_value(),
            expected,
        );
        let successor_path = fixture.successor_storage.join("runs.sqlite3");
        assert!(
            !successor_path.exists(),
            "inbox show must not create the successor ledger"
        );
        drop(private_file(&successor_path, FileAccess::CreateNew).assert_value());
        assert_eq!(
            fixture
                .backend
                .inbox_show(None, params.clone())
                .await
                .assert_value(),
            expected,
        );
        assert_eq!(std::fs::metadata(&successor_path).assert_value().len(), 0);
        let empty = SqliteRunLedger::open(&successor_path).assert_value();
        assert_eq!(
            fixture
                .backend
                .inbox_show(None, params.clone())
                .await
                .assert_value(),
            expected,
        );
        drop(empty);
        let successor = SqliteRunLedger::open(&successor_path).assert_value();
        successor
            .create_or_get(create(&fixture.successor_run_id))
            .await
            .assert_value();
        assert_eq!(
            fixture
                .backend
                .inbox_show(None, params.clone())
                .await
                .assert_value(),
            expected,
        );
        let mut handoff = fixture
            .backend
            .read_recovery_document(&fixture.run_id)
            .assert_value();
        handoff.successor_run_id = None;
        handoff.resumed_from = Some(fixture.run_id.clone());
        fixture
            .backend
            .write_recovery_document(&fixture.successor_run_id, &handoff)
            .assert_value();
        expected.successor_run_id = Some(fixture.successor_run_id.clone());
        let resolution = if expired {
            RunVectorContent::Expiry {
                request_id: request.id,
            }
        } else {
            RunVectorContent::Answer {
                answer_unavailable: false,
                answered_by: None,
                answered_at: None,
                request_id: request.id,
                answer: Some(
                    serde_json::from_value(serde_json::json!({
                        "signals":{"decision":"approved"}, "output":{}
                    }))
                    .assert_value(),
                ),
            }
        };
        successor
            .append(
                &fixture.successor_run_id,
                vec![vector_event(&fixture.successor_run_id, resolution).assert_value()],
            )
            .await
            .assert_value();
        expected.state = if expired {
            RequestState::Expired
        } else {
            RequestState::Answered
        };
        if !expired {
            expected.answer = Some(
                serde_json::from_value(serde_json::json!({
                    "signals":{"decision":"approved"}, "output":{}
                }))
                .assert_value(),
            );
            expected.answered_by = Some(openengine_cluster_protocol::AnsweredBy::unknown());
        }
        assert_eq!(
            fixture
                .backend
                .inbox_show(None, params)
                .await
                .assert_value(),
            expected,
        );
    }
}
