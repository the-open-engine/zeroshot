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

/// Bind an omitted question once and retain that selection through retries.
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
        let selected = self
            .command
            .from
            .as_ref()
            .and_then(|from| from.request_id())
            .cloned();
        let params = openengine_cluster_protocol::InboxShowParams {
            run_id: self.selector.run_id.clone(),
            part_id: None,
            request_id: selected.clone(),
        };
        let detail = context
            .backend
            .inbox_show(self.selector.target.as_deref(), params.clone())
            .await?;
        detail
            .validate_selection(&params)
            .map_err(|message| NativeV2CliError::Protocol(message.into()))?;
        if selected.is_none() && detail.state == openengine_cluster_protocol::RequestState::Answered
        {
            return Err(NativeV2CliError::Usage(
                "Select the original --request-id to retry an accepted answer".into(),
            ));
        }
        if let Some(openengine_cluster_protocol::RunResumeFrom::Answer { request_id, .. }) =
            &mut self.command.from
        {
            request_id.get_or_insert(detail.request.id.clone());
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
            let result = execute_resume(self.command.clone(), context, signal, output).await;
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
        if matches!(error, NativeV2CliError::Remote { details: Some(details), .. }
            if details.get("reason").and_then(serde_json::Value::as_str) == Some("run_state_changed"))
        {
            return true;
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
