//! The cause of a failed run reported by foreground `run`, `watch`, or ACP.
//!
//! The follow keeps the structured context from the terminal status. Older runs without context
//! fall back to durable error logs within a deadline and the caller's Ctrl-C signal.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use openengine_cluster_protocol::{
    BoundedLogMessage, EnumLabel, FailureContext, FailureDiagnostic, LogLevel, RunId,
    RunLogEventNotification, RunStatus, TerminalResult,
};

use super::super::{
    CliOutcome, CliRunStatus, CliRunWatchEventNotification, NativeV2CliBackend, NativeV2CliError,
};
use super::{DurableFollow, DurableFollowKind, DurableOutput, follow_durable_with_detach};

/// Most recent error log records a followed failed run reports; `zeroshot logs` keeps them all.
const MAX_REPORTED_ERRORS: usize = 5;
/// Bounds how long a followed failed run's error logs are read before the command exits.
const ERROR_LOG_DEADLINE: Duration = Duration::from_secs(5);

/// The latest error log records of a failed run and the command that shows its complete log.
///
/// Each record is a bounded protocol message without control characters, so it prints safely.
#[derive(Debug)]
pub struct RunFailure {
    run_id: RunId,
    target: Option<String>,
    errors: VecDeque<BoundedLogMessage>,
    memory_errors: VecDeque<BoundedLogMessage>,
    omitted: usize,
    complete: bool,
    context: Option<(EnumLabel, Box<FailureContext>)>,
}

/// Writes the ordinary watch output while retaining its terminal failure context.
pub(super) struct FailureOutput<'a, W> {
    output: &'a mut W,
    pub(super) origin: Option<RunId>,
    pub(super) context: Option<(EnumLabel, Box<FailureContext>)>,
}

impl<'a, W> FailureOutput<'a, W> {
    pub(super) fn new(output: &'a mut W) -> Self {
        Self {
            output,
            origin: None,
            context: None,
        }
    }

    pub(super) fn observe(&mut self, status: &CliRunStatus) {
        if let CliRunStatus::Target(RunStatus::Finished {
            terminal_result:
                TerminalResult::Failed {
                    reason,
                    context: Some(context),
                },
            ..
        }) = status
        {
            self.context = Some((reason.clone(), context.clone()));
        } else {
            self.context = None;
        }
    }
}

impl<W: std::io::Write> DurableOutput for FailureOutput<'_, W> {
    fn watch_event(&mut self, event: CliRunWatchEventNotification) -> Result<(), NativeV2CliError> {
        self.origin = Some(event.run_id.clone());
        self.observe(&event.status);
        super::write_json(self.output, &event)
    }

    fn log_event(&mut self, event: RunLogEventNotification) -> Result<(), NativeV2CliError> {
        super::write_json(self.output, &event)
    }
}

impl RunFailure {
    pub(in crate::native_v2_cli) fn run_id(&self) -> &RunId {
        &self.run_id
    }

    pub(in crate::native_v2_cli) fn from_context(
        run_id: RunId,
        target: Option<&str>,
        context: (EnumLabel, Box<FailureContext>),
    ) -> Self {
        Self {
            run_id,
            target: target.map(str::to_owned),
            complete: !context.1.incomplete,
            context: Some(context),
            errors: VecDeque::new(),
            memory_errors: VecDeque::new(),
            omitted: 0,
        }
    }

    #[cfg(test)]
    pub(in crate::native_v2_cli) fn read_for_test(run_id: RunId, target: Option<&str>) -> Self {
        Self {
            run_id,
            target: target.map(str::to_owned),
            errors: VecDeque::new(),
            memory_errors: VecDeque::new(),
            omitted: 0,
            complete: false,
            context: None,
        }
    }

    pub(super) async fn read<B, D>(
        backend: &B,
        target: Option<&str>,
        run: openengine_cluster_protocol::RunStatusParams,
        mut detach: Pin<&mut D>,
    ) -> Self
    where
        B: NativeV2CliBackend,
        D: Future<Output = ()> + ?Sized,
    {
        let openengine_cluster_protocol::RunStatusParams { run_id, part_id } = run;
        let mut failure = Self {
            run_id: run_id.clone(),
            target: target.map(str::to_owned),
            errors: VecDeque::new(),
            memory_errors: VecDeque::new(),
            omitted: 0,
            complete: false,
            context: None,
        };
        let read = async {
            loop {
                let follow = DurableFollow {
                    part_id: part_id.clone(),
                    backend,
                    target,
                    run_id: run_id.clone(),
                    kind: DurableFollowKind::Logs {
                        no_follow: false,
                        tail: None,
                    },
                    through_cursor: None,
                    initial_cursor: None,
                    execution: None,
                };
                let result =
                    follow_durable_with_detach(follow, detach.as_mut(), &mut failure).await;
                if !matches!(
                    result,
                    Err(NativeV2CliError::Ledger(
                        crate::v2_run_ledger::RunLedgerError::InvalidEvent(
                            "legacy recovery has no exact history boundary"
                        )
                    ))
                ) {
                    break result;
                }
                // Admission can precede recording the successor's exact history boundary.
                // Keep history strict and retry this read within the original deadline.
                failure.errors.clear();
                failure.memory_errors.clear();
                failure.omitted = 0;
                tokio::select! {
                    biased;
                    () = detach.as_mut() => break Ok(CliOutcome::Detached),
                    () = tokio::time::sleep(Duration::from_millis(20)) => {}
                }
            }
        };
        let read = tokio::time::timeout(ERROR_LOG_DEADLINE, read).await;
        failure.complete = matches!(read, Ok(Ok(CliOutcome::Completed)));
        failure
    }

    pub(super) fn report_memory(&self, finished: bool) {
        for error in &self.memory_errors {
            eprintln!("{}", error.as_str());
        }
        if let Some(notice) = self.incomplete_memory_notice(finished) {
            eprintln!("{notice}");
        }
    }

    pub(super) fn incomplete_memory_notice(&self, finished: bool) -> Option<String> {
        (finished && !self.complete).then(|| {
            let target = self
                .target
                .as_ref()
                .map(|target| format!(" --target {target}"))
                .unwrap_or_default();
            format!(
                "Active Memory log check incomplete; see zeroshot logs {}{target}",
                self.run_id.as_str()
            )
        })
    }
}

impl DurableOutput for RunFailure {
    fn watch_event(
        &mut self,
        _event: CliRunWatchEventNotification,
    ) -> Result<(), NativeV2CliError> {
        Ok(())
    }

    fn log_event(&mut self, event: RunLogEventNotification) -> Result<(), NativeV2CliError> {
        if event.record.level == LogLevel::Error {
            if event.execution.is_none()
                && (event.record.message.as_str().starts_with("Active Memory ")
                    || event.record.message.as_str().starts_with("[active_memory_"))
            {
                if self.memory_errors.len() == MAX_REPORTED_ERRORS {
                    self.memory_errors.pop_front();
                }
                self.memory_errors.push_back(event.record.message);
                return Ok(());
            }
            if self.errors.len() == MAX_REPORTED_ERRORS {
                self.errors.pop_front();
                self.omitted += 1;
            }
            self.errors.push_back(event.record.message);
        }
        Ok(())
    }
}

impl fmt::Display for RunFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("run finished unsuccessfully")?;
        if let Some((reason, context)) = &self.context {
            write!(formatter, ": {}", reason.as_str())?;
            if let Some(primary) = &context.primary {
                formatter.write_str("\nFailure:")?;
                write_diagnostic(formatter, primary)?;
            }
            write_diagnostics(formatter, "\nRecorded failures:", &context.recorded)?;
            write_diagnostics(
                formatter,
                "\nRecorded verifier results:",
                &context.verifiers,
            )?;
            for visit in &context.exhausted_loops {
                write!(formatter, "\nLoop {}", visit.node.as_str())?;
                write_indices(formatter, &visit.map_indices)?;
                write!(
                    formatter,
                    " exhausted after {} completed iterations",
                    visit.completed_iterations.get()
                )?;
            }
        } else if !self.errors.is_empty() {
            let shown = self.errors.len();
            if self.omitted == 0 {
                formatter.write_str("\nError logs:")?;
            } else {
                let total = shown + self.omitted;
                write!(formatter, "\nLatest {shown} of {total} error logs:")?;
            }
            for error in &self.errors {
                write!(formatter, "\n  {}", error.as_str())?;
            }
        }
        if !self.complete {
            formatter.write_str(if self.context.is_some() {
                "\nAdditional failure details may be missing; see the full run log."
            } else {
                "\nThe run log could not be read completely."
            })?;
        }
        write!(
            formatter,
            "\nFull run log: zeroshot logs {}",
            self.run_id.as_str()
        )?;
        if let Some(target) = &self.target {
            write!(formatter, " --target {target}")?;
        }
        Ok(())
    }
}

fn write_diagnostics(
    formatter: &mut fmt::Formatter<'_>,
    heading: &str,
    diagnostics: &[FailureDiagnostic],
) -> fmt::Result {
    if !diagnostics.is_empty() {
        formatter.write_str(heading)?;
        for diagnostic in diagnostics {
            write_diagnostic(formatter, diagnostic)?;
        }
    }
    Ok(())
}

fn write_diagnostic(
    formatter: &mut fmt::Formatter<'_>,
    diagnostic: &FailureDiagnostic,
) -> fmt::Result {
    formatter.write_str("\n  ")?;
    if let Some(execution) = &diagnostic.execution {
        formatter.write_str(execution.node.as_str())?;
        write_indices(formatter, &execution.map_indices)?;
        formatter.write_str(": ")?;
    }
    formatter.write_str(diagnostic.message.as_str())?;
    if let Some(cursor) = &diagnostic.cursor {
        write!(formatter, " (log {})", cursor.as_str())?;
    }
    Ok(())
}

fn write_indices(formatter: &mut fmt::Formatter<'_>, indices: &[u64]) -> fmt::Result {
    for index in indices {
        write!(formatter, "[{index}]")?;
    }
    Ok(())
}
