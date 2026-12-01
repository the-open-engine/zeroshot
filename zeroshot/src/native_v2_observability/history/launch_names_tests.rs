use std::sync::Arc;

use openengine_cluster_protocol::{IdempotencyKey, RunLaunchName, RunResumeRuntime};
use openengine_cluster_testkit::assertions::AssertValue;

use super::*;
use crate::native_v2_admission::NativeV2Admission;
use crate::v2_run_ledger::{CreateRun, RunEvent};
use crate::v2_run_ledger::sqlite::SqliteRunLedger;

#[tokio::test]
async fn launch_names_survive_admission_replay_replacement_and_sqlite_reopen() {
    for profile in [None, Some("original-profile")] {
        for environment in [None, Some("Original environment")] {
            let root = tempfile::tempdir().assert_value();
            let path = root.path().join("runs.sqlite3");
            let id = RunId::new(uuid::Uuid::now_v7().to_string());
            let mut original = crate::native_v2_runner::test_support::admitted();
            original.profile_name = profile.map(|name| RunLaunchName::new(name).assert_value());
            original.environment_name =
                environment.map(|name| RunLaunchName::new(name).assert_value());
            let submission = crate::native_v2_runtime_config::replacement_submission(
                &original,
                RunResumeRuntime::Exact {
                    runtime: original.runtime.clone(),
                },
                IdempotencyKey::new("launch-names").assert_value(),
            )
            .assert_value();
            let admitted = NativeV2Admission
                .admit(submission.clone())
                .await
                .assert_value();
            assert_eq!(admitted.profile_name, original.profile_name);
            assert_eq!(admitted.environment_name, original.environment_name);
            let digest = crate::native_v2_platform::submission_digest(&submission).assert_value();
            let mut renamed = submission.clone();
            renamed.profile_name = Some(RunLaunchName::new("renamed-profile").assert_value());
            renamed.environment_name = Some(RunLaunchName::new("Changed default").assert_value());
            assert_eq!(
                crate::native_v2_platform::submission_digest(&renamed).assert_value(),
                digest
            );
            let ledger = SqliteRunLedger::open(&path).assert_value();
            ledger
                .create_or_get(CreateRun {
                    run_id: id.clone(),
                    submission_key: submission.submission_key.clone(),
                    submission_digest: digest.clone(),
                    admitted: admitted.clone(),
                })
                .await
                .assert_value();
            let changed = NativeV2Admission.admit(renamed).await.assert_value();
            ledger
                .create_or_get(CreateRun {
                    run_id: RunId::new(uuid::Uuid::now_v7().to_string()),
                    submission_key: submission.submission_key,
                    submission_digest: digest,
                    admitted: changed,
                })
                .await
                .assert_value();
            ledger
                .append(&id, vec![RunEvent::RunStarted])
                .await
                .assert_value();
            drop(ledger);
            let ledger = Arc::new(SqliteRunLedger::open(&path).assert_value());
            let stored = ledger.get(&id).await.assert_value().assert_value();
            assert_eq!(stored.admitted.profile_name, original.profile_name);
            assert_eq!(stored.admitted.environment_name, original.environment_name);
            let replacement = crate::native_v2_runtime_config::replacement_submission(
                &stored.admitted,
                RunResumeRuntime::Uniform {
                    runtime: serde_json::from_value(json!({
                        "harness":"codex", "provider":"openai", "model":"replacement-model",
                        "size":"host"
                    }))
                    .assert_value(),
                },
                IdempotencyKey::new("successor").assert_value(),
            )
            .assert_value();
            let successor = NativeV2Admission.admit(replacement).await.assert_value();
            assert_eq!(successor.profile_name, original.profile_name);
            assert_eq!(successor.environment_name, original.environment_name);
            let history = RunHistoryService::with_sources(ledger, ControlCache::default(), None);
            let detail = history.definition(&id).await.assert_value();
            let archive = serde_json::to_vec(&detail).assert_value();
            let archived: RunDefinition = serde_json::from_slice(&archive).assert_value();
            assert_eq!(archived.profile_name, original.profile_name);
            assert_eq!(archived.environment_name, original.environment_name);
            let wire: Value = serde_json::from_slice(&archive).assert_value();
            assert_eq!(wire.get("profileName").and_then(Value::as_str), profile);
            assert_eq!(
                wire.get("environmentName").and_then(Value::as_str),
                environment
            );
        }
    }
}
