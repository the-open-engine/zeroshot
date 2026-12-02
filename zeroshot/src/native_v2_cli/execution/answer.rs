//! Addressed and serial answers share resume preflight and select one request owner.
use super::*;
use std::time::Duration;

const REQUEST_PREPARING: &str = "request_preparing";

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
    let (run, input, forward_github_token, request_id) = command;
    let selector = run.clone();
    let answer = read_request_answer(&input);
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
        api_observed_part: None,
        api_require_operation_key: false,
        operation_key: None,
        runtime: None,
        run,
        from: Some(from),
        api_default: false,
        discard_workspace_changes: false,
        forward_github_token,
    };
    let mut submission = AnswerSubmission { selector, command };
    let mut result = submission.submit(context, signal, output).await;
    if result.as_ref().is_err_and(|error| {
        !(request_id.is_some() && submission.retryable(error)) && definitive_rejection(error)
    }) && let Some(openengine_cluster_protocol::RunResumeFrom::Answer {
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
    explain_answer_file(input_error, &mut result);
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
        if context
            .backend
            .hosted_recovery_version(self.selector.target.as_deref())
            .await?
            == Some(openengine_cluster_protocol::HostedRecoveryVersion::V2)
        {
            return execute_resume(self.command.clone(), context, signal, output).await;
        }
        let targeted = self
            .command
            .from
            .as_ref()
            .and_then(|from| from.request_id())
            .is_some();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut delay = Duration::from_millis(50);
        loop {
            let result = match answer_part(context.backend, &self.selector, targeted).await {
                Ok(part) => {
                    self.command.run.part_id = Some(part);
                    execute_resume(self.command.clone(), context, signal, output).await
                }
                Err(error) => Err(error),
            };
            let Err(error) = &result else { return result };
            if !targeted || !self.retryable(error) || tokio::time::Instant::now() + delay > deadline
            {
                return result;
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(1));
        }
    }

    fn retryable(&self, error: &NativeV2CliError) -> bool {
        if let Some(current) = error.conflicting_part() {
            return self.selector.part_id.is_none()
                && self
                    .command
                    .run
                    .part_id
                    .as_ref()
                    .is_none_or(|part| part.as_str() != current);
        }
        matches!(error, NativeV2CliError::Remote { code, .. } if code == REQUEST_PREPARING)
            || needs_continuation(error)
    }
}

fn needs_continuation(error: &NativeV2CliError) -> bool {
    let NativeV2CliError::Remote {
        code,
        message,
        details,
    } = error
    else {
        return false;
    };
    if !code.eq_ignore_ascii_case(openengine_cluster_protocol::RUN_CONFLICT) {
        return false;
    }
    match details.as_ref().and_then(|value| value.get("reason")) {
        Some(reason) => reason == openengine_cluster_protocol::SUSPENDED_CONTINUATION_REQUIRED,
        // Older controllers returned this specific conflict without a reason.
        None => message == "request needs a suspended continuation",
    }
}

/// A transport failure or temporary refusal can leave an answer available for another attempt.
fn definitive_rejection(error: &NativeV2CliError) -> bool {
    match error {
        NativeV2CliError::Usage(_) | NativeV2CliError::RunNotFound { .. } => true,
        NativeV2CliError::Remote { code, details, .. } => {
            match details
                .as_ref()
                .and_then(|details| details.get("httpStatus"))
                .and_then(serde_json::Value::as_u64)
            {
                Some(status) => (400..500).contains(&status) && !matches!(status, 408 | 429),
                None => {
                    code.eq_ignore_ascii_case(openengine_cluster_protocol::RUN_CONFLICT)
                        || code.eq_ignore_ascii_case(openengine_cluster_protocol::NOT_FOUND)
                        || code.eq_ignore_ascii_case("invalid_request")
                        || code == openengine_cluster_protocol::SCHEMA_VIOLATION
                }
            }
        }
        _ => false,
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

async fn answer_part<B: NativeV2CliBackend>(
    backend: &B,
    run: &RunSelector,
    targeted: bool,
) -> Result<RunId, NativeV2CliError> {
    backend.validate_request_ask(run.target.as_deref()).await?;
    let status = answer_status(backend, run).await?;
    if targeted
        && matches!(
            status.status,
            CliRunStatus::Queued(_) | CliRunStatus::Target(RunStatus::Admitted {})
        )
        && status.workspace_recovery.resumed_from.is_some()
    {
        if status.controller.is_some() {
            return Err(NativeV2CliError::Target(
                "request continuation is unavailable".into(),
            ));
        }
        return Err(NativeV2CliError::Remote {
            code: REQUEST_PREPARING.into(),
            message: "request continuation is preparing; retry this answer".into(),
            details: None,
        });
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
