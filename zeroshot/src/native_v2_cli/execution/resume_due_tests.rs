use super::*;
use crate::native_v2_cli::{CliRunStatusResult, NeverDetach, parse_native_v2_args};
use crate::native_v2_cli::tests::support::{Call, FakeBackend};
use openengine_cluster_protocol::HostedRecoveryVersion;
use serde_json::Value;

fn wait(id: &str, due: u64) -> CliRunStatusResult {
    serde_json::from_value(json!({
        "runId":id, "partId":format!("{id}-part"), "currentPartId":format!("{id}-part"),
        "title":"Wait", "size":"medium", "atCursor":"v2:3",
        "status":{"phase":"suspended", "reason":"wait", "node":"timer", "createdAt":1,
            "wait":{"dueAt":due}},
        "workspaceRecovery":{"recoverable":true}
    }))
    .unwrap()
}

async fn batch(
    backend: &FakeBackend,
    target: Option<&str>,
) -> (Result<CliOutcome, NativeV2CliError>, Vec<Value>) {
    let mut arguments = vec!["resume", "--due"];
    if let Some(target) = target {
        arguments.extend(["--target", target]);
    }
    let command =
        parse_native_v2_args(arguments.into_iter().map(std::ffi::OsString::from)).unwrap();
    let environment = |_: &str| None;
    let context = CliExecutionContext::new(backend, &environment);
    let mut output = Vec::new();
    let outcome =
        execute_native_v2_cli_with_context(command, &context, &mut NeverDetach, &mut output).await;
    let lines = serde_json::Deserializer::from_slice(&output)
        .into_iter::<Value>()
        .map(Result::unwrap)
        .collect();
    (outcome, lines)
}

#[test]
fn selection_uses_absolute_deadlines_including_equality_and_ignores_other_phases() {
    let scan = UnixTimestampMillis::new(100).unwrap();
    assert!(!is_due(&wait("future", 101), scan));
    assert!(is_due(&wait("equal", 100), scan));
    assert!(is_due(&wait("past", 99), scan));
    for status in [
        json!({"phase":"suspended", "reason":"command", "node":"timer", "createdAt":1}),
        json!({"phase":"suspended", "reason":"request", "node":"approval", "createdAt":1,
            "request":{"id":"question-1","text":"Approve?","signals":{},"output":{"kind":"record","fields":{}},"expiresAt":2}}),
        json!({"phase":"running", "activeExecutions":[]}),
        json!({"phase":"stopping", "activeExecutions":[]}),
        json!({"phase":"finished", "terminalResult":{"status":"failed", "reason":"worker_failed"}}),
        json!({"phase":"admitted"}),
        json!({"phase":"queued"}),
    ] {
        let mut entry = wait("unrelated", 1);
        entry.status = serde_json::from_value(status).unwrap();
        assert!(!is_due(&entry, scan));
    }
}

#[tokio::test]
async fn batch_pins_parts_continues_after_refusals_and_reports_each_result() {
    for target in [None, Some("direct")] {
        let mut missing_workspace = wait("missing-workspace", 1);
        missing_workspace.workspace_recovery.recoverable = false;
        let mut missing_credentials = wait("missing-credentials", 1);
        missing_credentials
            .workspace_recovery
            .connection_requirements =
            serde_json::from_value(json!({"provider":["MISSING_KEY"]})).unwrap();
        let backend = FakeBackend::with_due_inventory(vec![
            wait("early-at-owner", 1),
            missing_workspace,
            missing_credentials,
            wait("good", 1),
            wait("future", openengine_cluster_protocol::MAX_SAFE_GENERATION),
        ])
        .with_due_refusal("early-at-owner", "wait is not due at the owning target")
        .with_due_refusal(
            "missing-credentials",
            "missing declared connection MISSING_KEY",
        );
        let (outcome, lines) = batch(&backend, target).await;
        assert!(outcome.is_err());
        assert_eq!(lines.len(), 5);
        for (line, id) in
            lines[..3]
                .iter()
                .zip(["early-at-owner", "missing-workspace", "missing-credentials"])
        {
            assert_eq!(line["action"], "failed");
            assert_eq!(line["runId"], id);
            assert!(line["error"]["message"].is_string());
        }
        assert_eq!(lines[3]["action"], "resumed");
        assert_eq!(lines[3]["result"]["resumedFromPartId"], "good-part");
        assert_eq!(lines[4], json!({"attempted":4,"resumed":1,"failed":3}));
        let attempts: Vec<_> = backend
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Resume {
                    target: actual,
                    params,
                    discard_workspace_changes,
                } => {
                    assert_eq!(actual.as_deref(), target);
                    assert!(!discard_workspace_changes);
                    assert_eq!(params.from, None);
                    assert_eq!(
                        params.part_id.as_str(),
                        format!("{}-part", params.run_id.as_str())
                    );
                    Some(params.run_id.as_str().to_owned())
                }
                Call::Checkpoints { .. } => panic!("due continuation must never rewind"),
                _ => None,
            })
            .collect();
        assert_eq!(attempts, ["early-at-owner", "missing-credentials", "good"]);
    }
}

#[tokio::test]
async fn stale_inventory_cannot_follow_a_failed_or_command_suspended_successor() {
    for status in [
        json!({"phase":"finished", "terminalResult":{"status":"failed","reason":"worker_failed"}}),
        json!({"phase":"suspended", "reason":"command", "node":"timer", "createdAt":1}),
    ] {
        let mut newer = wait("stale", 1);
        newer.current_part_id = RunId::new("newer-part");
        newer.part_id = newer.current_part_id.clone();
        newer.status = serde_json::from_value(status).unwrap();
        let backend =
            FakeBackend::with_due_inventory(vec![wait("stale", 1)]).with_due_status(newer);
        let (outcome, lines) = batch(&backend, None).await;
        assert!(outcome.is_err());
        assert_eq!(lines[0]["action"], "failed");
        assert!(
            backend
                .calls()
                .iter()
                .all(|call| !matches!(call, Call::Resume { .. } | Call::Checkpoints { .. }))
        );
    }
}

#[tokio::test]
async fn changed_phase_of_the_selected_part_refuses_without_rewind() {
    let mut stopped = wait("stopped", 1);
    stopped.status = serde_json::from_value(
        json!({"phase":"finished","terminalResult":{"status":"failed","reason":"worker_failed"}}),
    )
    .unwrap();
    let backend =
        FakeBackend::with_due_inventory(vec![wait("stopped", 1)]).with_due_status(stopped);
    let (_, lines) = batch(&backend, None).await;
    assert_eq!(lines[0]["action"], "failed");
    assert!(
        !backend
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Resume { .. } | Call::Checkpoints { .. }))
    );
}

#[tokio::test]
async fn empty_batch_succeeds_and_hosted_recovery_refuses_before_listing() {
    let backend = FakeBackend::default();
    let (outcome, lines) = batch(&backend, None).await;
    assert_eq!(outcome.unwrap(), CliOutcome::Completed);
    assert_eq!(lines, vec![json!({"attempted":0,"resumed":0,"failed":0})]);
    for version in [HostedRecoveryVersion::V1, HostedRecoveryVersion::V2] {
        let backend = FakeBackend::default().with_hosted_recovery(version);
        let context = CliExecutionContext::new(&backend, &|_| None);
        assert!(
            execute(
                (Some("hosted".into()), Default::default(), false),
                &context,
                &mut Vec::new()
            )
            .await
            .is_err()
        );
        assert!(backend.calls().is_empty());
    }
}

#[test]
fn parser_rejects_batch_rewinds_runtime_replacements_and_single_part_options() {
    for incompatible in [
        vec!["run-id"],
        vec!["--part", "part-id"],
        vec!["--restart"],
        vec!["--from-checkpoint", "c1"],
        vec!["--discard-workspace-changes"],
        vec!["--runtime-config", "runtime.json"],
        vec!["--uniform-runtime-config", "runtime.json"],
        vec!["--operation-key", "key"],
        vec!["--api-observed-part", "part-id"],
        vec!["--api-require-operation-key"],
    ] {
        let arguments = [vec!["resume", "--due"], incompatible].concat();
        assert!(parse_native_v2_args(arguments.into_iter().map(std::ffi::OsString::from)).is_err());
    }
    for args in [
        vec!["resume"],
        vec!["resume", "--due", "--forward-gh-token"],
    ] {
        assert!(parse_native_v2_args(args.into_iter().map(std::ffi::OsString::from)).is_err());
    }
}
