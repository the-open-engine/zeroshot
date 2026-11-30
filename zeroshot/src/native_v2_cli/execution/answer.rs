//! Addressed and serial answers share resume preflight and select one request owner.
use super::*;

pub(super) async fn execute_answer<B: NativeV2CliBackend, S: DetachSignal, W: Write>(
    command: (
        RunSelector,
        std::path::PathBuf,
        bool,
        Option<openengine_cluster_protocol::VectorId>,
    ),
    context: &CliExecutionContext<'_, B>,
    signal: &mut S,
    output: &mut W,
) -> Result<CliOutcome, NativeV2CliError> {
    let (mut run, input, forward_github_token, request_id) = command;
    let selector = run.clone();
    let part = answer_part(context.backend, &run, request_id.is_some()).await;
    let answer = read_request_answer(&input);
    run.part_id = Some(match part {
        Ok(part) => part,
        Err(error) => {
            if let Ok(openengine_cluster_protocol::RunResumeFrom::Answer { output, .. }) = &answer {
                let _ = context
                    .backend
                    .release_rejected_answer_uploads(&run, request_id.as_ref(), output)
                    .await;
            }
            return Err(error);
        }
    });
    let (mut from, input_error) = match answer {
        Ok(from) => (from, None),
        Err(error) => (
            // Only the owning controller knows whether the deadline passed. An invalid
            // result lets it apply expiry even when the file cannot be parsed, and can
            // never answer a pending request because the output must be a record.
            openengine_cluster_protocol::RunResumeFrom::Answer {
                request_id: None,
                signals: Default::default(),
                output: serde_json::Value::Null,
            },
            Some(error),
        ),
    };
    if let openengine_cluster_protocol::RunResumeFrom::Answer { request_id: id, .. } = &mut from {
        *id = request_id.clone();
    }
    let command = RunResumeCommand {
        runtime: None,
        run,
        from: Some(from),
        api_default: false,
        discard_workspace_changes: false,
        forward_github_token,
    };
    let mut submission = AnswerSubmission { selector, command };
    let mut result = submission.submit(context, signal, output).await;
    explain_answer_file(input_error, &mut result);
    if result.is_err()
        && let Some(openengine_cluster_protocol::RunResumeFrom::Answer {
            output: answer_output,
            ..
        }) = &submission.command.from
    {
        let _ = context
            .backend
            .release_rejected_answer_uploads(
                &submission.command.run,
                request_id.as_ref(),
                answer_output,
            )
            .await;
    }
    result
}

/// Keep the caller's optional part guard while retrying a concrete observed part.
struct AnswerSubmission {
    selector: RunSelector,
    command: RunResumeCommand,
}

impl AnswerSubmission {
    async fn submit<B: NativeV2CliBackend, S: DetachSignal, W: Write>(
        &mut self,
        context: &CliExecutionContext<'_, B>,
        signal: &mut S,
        output: &mut W,
    ) -> Result<CliOutcome, NativeV2CliError> {
        let command = &mut self.command;
        let targeted = command
            .from
            .as_ref()
            .and_then(|from| from.request_id())
            .is_some();
        let mut retried_suspension = None;
        loop {
            let result = execute_resume(command.clone(), context, signal, output).await;
            let Err(error) = &result else {
                break result;
            };
            if !targeted {
                break result;
            }
            let next =
                match next_answer_attempt(context.backend, &self.selector, &command.run, error)
                    .await
                {
                    Ok(Some(part)) => part,
                    Ok(None) => break result,
                    Err(error) => break Err(error),
                };
            if command.run.part_id.as_ref() == Some(&next) {
                if retried_suspension.as_ref() == Some(&next) {
                    break result;
                }
                retried_suspension = Some(next.clone());
            }
            command.run.part_id = Some(next);
        }
    }
}

fn explain_answer_file(
    input_error: Option<String>,
    result: &mut Result<CliOutcome, NativeV2CliError>,
) {
    if let (Some(input_error), Err(NativeV2CliError::Remote { message, .. })) =
        (input_error, result)
    {
        // A path names only the placeholder's shape; any other refusal (in particular expiry and
        // its successor) stays first.
        if message.starts_with('$') {
            *message = format!("answer file: {input_error}");
        } else {
            message.push_str("; answer file: ");
            message.push_str(&input_error);
        }
    }
}

/// A suspended part needs one fresh credential preflight. An unpinned answer can also
/// follow its question through a successor published by a concurrent sibling answer.
async fn next_answer_attempt<B: NativeV2CliBackend>(
    backend: &B,
    selector: &RunSelector,
    attempted: &RunSelector,
    error: &NativeV2CliError,
) -> Result<Option<RunId>, NativeV2CliError> {
    if let Some(current) = error.conflicting_part() {
        if selector.part_id.is_some()
            || attempted.part_id.as_ref().map(RunId::as_str) == Some(current)
        {
            return Ok(None);
        }
        let next = answer_part(backend, selector, true).await?;
        return Ok((Some(&next) != attempted.part_id.as_ref()).then_some(next));
    }
    let needs_successor = matches!(error, NativeV2CliError::Remote { code, message, .. }
        if code == openengine_cluster_protocol::RUN_CONFLICT && message == "request needs a suspended continuation");
    Ok(if needs_successor {
        attempted.part_id.clone()
    } else {
        None
    })
}

async fn answer_part<B: NativeV2CliBackend>(
    backend: &B,
    run: &RunSelector,
    targeted: bool,
) -> Result<RunId, NativeV2CliError> {
    backend.validate_request_ask(run.target.as_deref()).await?;
    let status = answer_status(backend, run).await?;
    if targeted
        && matches!(status.status, CliRunStatus::Target(RunStatus::Admitted {}))
        && status.workspace_recovery.resumed_from.is_some()
    {
        return await_request_continuation(backend, run).await;
    }
    if targeted
        && matches!(
            status.status,
            CliRunStatus::Target(
                RunStatus::Running {
                    graph_result: None,
                    ..
                } | RunStatus::Suspended { .. }
            )
        )
    {
        return Ok(status.part_id);
    }
    serial_request_part(status)
}

fn serial_request_part(
    status: crate::native_v2_cli::CliRunStatusResult,
) -> Result<RunId, NativeV2CliError> {
    let CliRunStatus::Target(RunStatus::Suspended { suspension, .. }) = status.status else {
        return Err(request_error("answer requires a suspended run"));
    };
    let openengine_cluster_protocol::RunSuspension::Request { .. } = &suspension else {
        return Err(request_error(format!(
            "answer requires a request; suspension reason is {}",
            if suspension.due_at().is_some() {
                "wait"
            } else {
                "command"
            }
        )));
    };
    Ok(status.part_id)
}

async fn answer_status<B: NativeV2CliBackend>(
    backend: &B,
    run: &RunSelector,
) -> Result<crate::native_v2_cli::CliRunStatusResult, NativeV2CliError> {
    let status = backend
        .run_status(
            run.target.as_deref(),
            RunStatusParams {
                part_id: run.part_id.clone(),
                run_id: run.run_id.clone(),
            },
        )
        .await?;
    if status.part_id != status.current_part_id {
        return Err(stale_part(&status.current_part_id));
    }
    if let Some(successor) = status.workspace_recovery.successor_run_id {
        return Err(request_error(format!(
            "run already has successor {}",
            successor.as_str()
        )));
    }
    Ok(status)
}

async fn await_request_continuation<B: NativeV2CliBackend>(
    backend: &B,
    run: &RunSelector,
) -> Result<RunId, NativeV2CliError> {
    // The first successor status can precede restoration of its pending questions. Read current
    // snapshots until it starts; opening a watch at this cursor would replay inherited history.
    let mut delay = std::time::Duration::from_millis(50);
    loop {
        tokio::time::sleep(delay).await;
        let status = answer_status(backend, run).await?;
        match status.status {
            CliRunStatus::Target(RunStatus::Admitted {}) if status.controller.is_none() => {
                delay = (delay * 2).min(std::time::Duration::from_secs(1));
            }
            CliRunStatus::Target(
                RunStatus::Running {
                    graph_result: None, ..
                }
                | RunStatus::Suspended { .. },
            ) => return Ok(status.part_id),
            _ => return Err(request_error("request continuation is unavailable")),
        }
    }
}

fn read_request_answer(
    input: &std::path::Path,
) -> Result<openengine_cluster_protocol::RunResumeFrom, String> {
    use std::io::Read;
    let file = std::fs::File::open(input)
        .map_err(|error| format!("$: cannot read answer file: {error}"))?;
    let mut bytes = Vec::new();
    file.take(openengine_cluster_protocol::MAX_VECTOR_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("$: cannot read answer file: {error}"))?;
    if bytes.len() > openengine_cluster_protocol::MAX_VECTOR_RESPONSE_BYTES {
        return Err("$: answer exceeds node result size limit".to_owned());
    }
    let answer = crate::native_v2_request::parse_answer(&bytes)?;
    let from = openengine_cluster_protocol::RunResumeFrom::Answer {
        request_id: None,
        signals: answer.signals,
        output: answer.output,
    };
    // A legal node completion includes this result plus its execution envelope. Refuse
    // necessarily oversized results without sending them through a smaller transport bound.
    if serde_json::to_vec(&from)
        .map_err(|error| format!("$: {error}"))?
        .len()
        > crate::v2_run_ledger::MAX_EVENT_BYTES
    {
        return Err("$: answer exceeds node result size limit".to_owned());
    }
    Ok(from)
}
