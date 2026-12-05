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
    let workspace_choice = workspace_choice(&command, context, addressed).await?;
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

/// A host without workspace preservation would restore files on a failed run's resume, so a
/// keep request stays refused there. Continuing a suspension restores nothing on any host.
/// Status is read only after the connector's refusal, and only for a plain resume: on every
/// other path the gateway alone resolves the head, as the module contract requires.
///
/// A caller-retained operation key may repeat a continuation the host already accepted, whose
/// run has since moved on. While the run has not finished, such a host starts nothing new for
/// the key and can only return the accepted receipt, so the request is still sent.
async fn workspace_choice<B: NativeV2CliBackend>(
    command: &RunResumeCommand,
    context: &CliExecutionContext<'_, B>,
    addressed: bool,
) -> Result<Option<bool>, NativeV2CliError> {
    let target = command.run.target.as_deref();
    let discard = command.discard_workspace_changes;
    let refusal = match context
        .backend
        .resume_workspace_choice(target, discard, addressed)
        .await
    {
        Err(refusal @ NativeV2CliError::Usage(_)) if command.from.is_none() => refusal,
        choice => return choice,
    };
    let status = context
        .backend
        .run_status(
            target,
            RunStatusParams {
                run_id: command.run.run_id.clone(),
                part_id: command.run.part_id.clone(),
            },
        )
        .await?;
    let finished = matches!(
        &status.status,
        CliRunStatus::Target(RunStatus::Finished { .. })
    );
    let replay = command.operation_key.is_some() && !finished;
    if !replay && !safe_workspace_continuation(command, &status.status, addressed) {
        return Err(match &command.operation_key {
            // An earlier request with this key may have been accepted before the run ended.
            Some(_) => NativeV2CliError::Usage("target cannot preserve the current workspace during recovery; this request was not sent. If an earlier request with this operation key was accepted, the run has already continued: read its status".into()),
            None => refusal,
        });
    }
    context
        .backend
        .resume_workspace_choice(target, discard, true)
        .await
}
