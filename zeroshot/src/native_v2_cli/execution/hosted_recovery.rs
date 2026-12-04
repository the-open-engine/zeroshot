//! The v2 gateway owns selection, handoffs and operation replay. Do not apply native/v1
//! eligibility or head guards here: even a stale explicit pin may identify an accepted replay.
use super::*;
use openengine_cluster_protocol::{HostedRunResumeParams, RecoveryOperationKey};

pub(super) async fn resume<B: NativeV2CliBackend, W: Write>(
    command: RunResumeCommand,
    context: &CliExecutionContext<'_, B>,
    output: &mut W,
) -> Result<CliOutcome, NativeV2CliError> {
    let runtime = prepare_resume_runtime(&command)?;
    if let Some(runtime) = &runtime {
        context
            .backend
            .validate_resume_runtime(&command.run, runtime, false)
            .await?;
    }
    let addressed = matches!(
        command.from,
        Some(
            openengine_cluster_protocol::RunResumeFrom::Answer { .. }
                | openengine_cluster_protocol::RunResumeFrom::Expiry { .. }
        )
    );
    if !addressed && command.api_require_operation_key && command.operation_key.is_none() {
        return Err(NativeV2CliError::Usage(
            "hosted v2 SDK recovery requires operation_key; generate and retain a key before calling resume, and reuse it with identical arguments after a lost response".into(),
        ));
    }
    let operation_key = if addressed {
        command.operation_key.clone()
    } else {
        Some(command.operation_key.clone().unwrap_or_else(|| {
            RecoveryOperationKey::new(uuid::Uuid::now_v7().to_string())
                .expect("UUID is an operation key")
        }))
    };
    // Hosted credentials are selected by the authenticated host. Only explicitly forwarded
    // source credentials cross this boundary; never select a new physical head for a replay.
    let github_token = if command.forward_github_token {
        Some(read_github_token(context.environment)?.ok_or_else(|| {
            NativeV2CliError::Usage("--forward-gh-token requires GH_TOKEN".into())
        })?)
    } else {
        None
    };
    let workspace_choice = context
        .backend
        .resume_workspace_choice(
            command.run.target.as_deref(),
            command.discard_workspace_changes,
            addressed,
        )
        .await?;
    let params = HostedRunResumeParams {
        discard_workspace_changes: workspace_choice,
        run_id: command.run.run_id.clone(),
        part_id: command.run.part_id,
        operation_key,
        from: command.from,
        runtime,
        connections: Default::default(),
        connection_resolver: None,
        github_token,
        git_credentials: None,
        commit_identity: None,
        commit_co_author: None,
    };
    params
        .validate()
        .map_err(|message| NativeV2CliError::Usage(message.into()))?;
    if let Some(key) = &params.operation_key {
        eprintln!(
            "Recovery operation key: {}. Reuse --operation-key with the identical request if the response is lost.",
            key.as_str()
        );
    }
    let result = context
        .backend
        .hosted_resume_v2(command.run.target.as_deref(), params)
        .await?;
    if result.run_id != command.run.run_id {
        return Err(NativeV2CliError::Protocol(
            "hosted v2 receipt returned a different logical run".into(),
        ));
    }
    write_json(output, &result)?;
    Ok(CliOutcome::Completed)
}
