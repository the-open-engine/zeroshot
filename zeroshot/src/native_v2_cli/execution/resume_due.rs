//! One inventory pass, using ordinary continuation with the inventory's exact part guard.
use super::*;
use openengine_cluster_protocol::UnixTimestampMillis;
use serde_json::json;

pub(super) async fn execute<B: NativeV2CliBackend, W: Write>(
    route: (
        Option<String>,
        super::super::local::LocalControllerMode,
        bool,
    ),
    context: &CliExecutionContext<'_, B>,
    output: &mut W,
) -> Result<CliOutcome, NativeV2CliError> {
    let (target, controller, forward_github_token) = route;
    if context
        .backend
        .hosted_recovery_version(target.as_deref())
        .await?
        .is_some()
    {
        return Err(NativeV2CliError::Usage(
            "--due supports local and direct targets only".into(),
        ));
    }
    let scan_time = crate::native_v2_runner::current_timestamp();
    let inventory = context
        .backend
        .run_list(target.as_deref(), HostedRunListPageParams::default())
        .await?;
    let mut resumed = 0;
    let mut failed = 0;
    for entry in inventory
        .runs
        .into_iter()
        .filter(|entry| is_due(entry, scan_time))
    {
        let command = RunResumeCommand {
            api_observed_part: None,
            api_require_operation_key: false,
            operation_key: None,
            runtime: None,
            run: RunSelector {
                target: target.clone(),
                controller,
                run_id: entry.run_id.clone(),
                part_id: None,
            },
            from: None,
            discard_workspace_changes: false,
            forward_github_token,
        };
        let action =
            match resume_native(command, context, Some((scan_time, entry.at_cursor.clone()))).await
            {
                Ok(result) => {
                    resumed += 1;
                    json!({"action":"resumed", "runId":entry.run_id,
                    "result":result})
                }
                Err(error) => {
                    failed += 1;
                    json!({"action":"failed", "runId":entry.run_id,
                    "error":error.diagnostic()})
                }
            };
        write_json(output, &action)?;
    }
    write_json(
        output,
        &json!({"attempted":resumed + failed, "resumed":resumed, "failed":failed}),
    )?;
    if failed != 0 {
        return Err(NativeV2CliError::Usage(format!(
            "{failed} due-wait resume attempts failed; see the JSON actions"
        )));
    }
    Ok(CliOutcome::Completed)
}

pub(super) fn is_due(
    entry: &super::super::CliRunStatusResult,
    scan_time: UnixTimestampMillis,
) -> bool {
    matches!(&entry.status, CliRunStatus::Target(RunStatus::Suspended { suspension, .. })
        if suspension.due_at().is_some_and(|due| due <= scan_time))
}

#[cfg(test)]
#[path = "resume_due_tests.rs"]
mod tests;
