//! Deterministic steps and verifiers with JSON I/O and shared process containment.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::{FutureExt, future::FusedFuture};
use openengine_cluster_protocol::{WorkerErrorCode, WorkerOutcome};

use super::stateless::StatelessSession;

use crate::execution::WorkspaceAccessMode;
use crate::execution::driver::WorkspaceCapability;
use crate::execution::process::{
    HostedProcessPool, LocalProcessRunner, MAX_PROCESS_MESSAGE_BYTES, ProcessLaunchEvidence,
    ProcessSessionCommand, ProcessStdout,
};
use crate::native_v2_capsule::provider_process::{
    LocalHarnessEnvironment, apply_execution_environment, current_process_environment,
    ProviderExecution, ProviderExecutionFiles, ProviderFilesystemConfig, ProviderProcessRunners,
    ProviderSessionCore, extend_declared_environment, redaction_values, report_verifier_result,
    safe_provider_text, send_process_input,
};
use crate::native_v2_contract::{NodeCompletion, NodeInvocation, NodeRuntimeBinding, TokenUsageDelta};
use crate::native_v2_runner::{
    DriverControl, DriverInvocation, LiveOutput, LiveOutputStream, NodeDriver, NodeRunnerError,
    NodeSession, ResolvedEnvironment, SessionFactory, bounded_log_text,
};
use crate::v2_run_ledger::{RunEvent, validate_event};

use crate::script_effects as effects;

mod stderr;

struct HostedScripts {
    pool: HostedProcessPool,
    runtime_home: PathBuf,
    transport: BTreeMap<String, String>,
}

pub(crate) struct ScriptAdapter {
    effects_root: Option<PathBuf>,
    hosted: Option<HostedScripts>,
    workspace: PathBuf,
    environment: BTreeMap<String, String>,
}

fn script_environment(captured: &LocalHarnessEnvironment) -> BTreeMap<String, String> {
    let mut environment = [
        "PATH",
        "USERPROFILE",
        "TMPDIR",
        "TEMP",
        "TMP",
        "SystemRoot",
        "SYSTEMROOT",
        "WINDIR",
        "PATHEXT",
        "LANG",
        "LC_ALL",
    ]
    .into_iter()
    .filter_map(|name| {
        captured
            .get(name)
            .map(|value| (name.to_owned(), value.clone()))
    })
    .collect::<BTreeMap<_, _>>();
    if let Some(home) = captured.user_home() {
        environment.insert("HOME".to_owned(), home.clone());
        #[cfg(windows)]
        environment
            .entry("USERPROFILE".to_owned())
            .or_insert_with(|| home.clone());
    }
    environment
}

impl ScriptAdapter {
    pub(crate) fn new(workspace: PathBuf, captured: Option<&BTreeMap<String, String>>) -> Self {
        let captured = LocalHarnessEnvironment::new(
            captured
                .cloned()
                .unwrap_or_else(current_process_environment),
        );
        let environment = script_environment(&captured);
        Self {
            effects_root: None,
            hosted: None,
            workspace,
            environment,
        }
    }

    pub(crate) fn hosted(
        filesystem: &crate::native_v2_capsule::CapsuleFilesystem,
        pool: HostedProcessPool,
        environment: BTreeMap<String, String>,
        transport: BTreeMap<String, String>,
    ) -> Self {
        Self {
            workspace: filesystem.workspace.clone(),
            environment,
            hosted: Some(HostedScripts {
                pool,
                runtime_home: filesystem.runtime_home.clone(),
                transport,
            }),
            effects_root: None,
        }
    }

    pub(super) fn with_effects_root(mut self, root: Option<PathBuf>) -> Self {
        self.effects_root = root;
        self
    }

    async fn specification(
        &self,
        invocation: &DriverInvocation,
        control: &DriverControl,
    ) -> Result<ScriptLaunch, NodeRunnerError> {
        let NodeRuntimeBinding::Script { command, .. } = &invocation.node.binding else {
            return Err(NodeRunnerError::InvalidRole);
        };
        let mut environment = self.environment.clone();
        let files = if let Some(hosted) = &self.hosted {
            let config = ProviderFilesystemConfig {
                runners: ProviderProcessRunners::hosted(hosted.pool),
                root: &hosted.runtime_home,
                workspace: &self.workspace,
            };
            let session = ProviderSessionCore::new();
            let files = ProviderExecution::new(config, invocation, &session)
                .prepare(control)
                .await
                .map_err(|_| NodeRunnerError::Driver)?;
            environment.insert("HOME".into(), files.home().to_string_lossy().into_owned());
            environment.insert(
                "TMPDIR".into(),
                files.scratch_text().map_err(|_| NodeRunnerError::Driver)?,
            );
            extend_declared_environment(&mut environment, &invocation.environment)?;
            // A run may declare proxy variables. The host's public egress policy takes precedence.
            environment.extend(hosted.transport.clone());
            Some(files)
        } else {
            environment.extend(
                invocation
                    .environment
                    .iter()
                    .map(|(key, value)| (key.as_str().to_owned(), value.to_owned())),
            );
            None
        };
        environment.extend(crate::native_v2_hosting::remote_proxy::environment(
            &invocation.node.reference.run_id,
        ));
        apply_execution_environment(&mut environment, invocation)?;
        let argv = command.as_slice();
        let command = ProcessSessionCommand {
            program: argv[0].clone(),
            argv: argv[1..].to_vec(),
            environment,
            workspace: WorkspaceCapability {
                current_dir: self.workspace.clone(),
                mode: WorkspaceAccessMode::ReadWrite,
            },
            deadline: None,
        };
        Ok(ScriptLaunch { command, files })
    }

    async fn execute(
        &self,
        invocation: &DriverInvocation,
        control: &DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        if control.is_cancelled() {
            return Err(NodeRunnerError::Cancelled);
        }
        let specification = self.specification(invocation, control).await?;
        let input =
            serde_json::to_vec(&invocation.node.input).map_err(|_| NodeRunnerError::Driver)?;
        if input.len() > MAX_PROCESS_MESSAGE_BYTES {
            return fail(
                control,
                WorkerErrorCode::Malformed,
                "script input exceeds 8 MiB",
            )
            .await;
        }
        let reservation = if let NodeRuntimeBinding::Script {
            effect: Some(effect),
            ..
        } = &invocation.node.binding
        {
            match effects::reserve(self.effects_root.as_deref(), effect, &invocation.node.input)
                .await
            {
                Ok(effects::Reservation::Existing(bytes)) => {
                    return parse_output(&bytes, invocation, control, &self.workspace).await;
                }
                Ok(effects::Reservation::Granted(grant)) => Some(grant),
                Err(error) => {
                    return fail(control, WorkerErrorCode::Refusal, &error.to_string()).await;
                }
            }
        } else {
            None
        };
        // A stop can arrive while waiting for another process's durable reservation.
        // Leave any granted action held and decline to start the provider process.
        if control.is_cancelled() {
            return Err(NodeRunnerError::Cancelled);
        }
        let output = run_process(specification, &input, invocation, control).await?;
        let bytes = match output.transfer {
            Ok(bytes) => bytes,
            Err((code, message)) => return fail(control, code, message).await,
        };
        if let Some((code, message)) = process_failure(&output.process) {
            return fail(control, code, message).await;
        }
        let outcome = parse_output(&bytes, invocation, control, &self.workspace).await?;
        if let Some(grant) = reservation {
            if outcome.error_code().is_none() && grant.confirm(bytes).await.is_err() {
                return fail(
                    control,
                    WorkerErrorCode::Refusal,
                    "script effect receipt could not be confirmed",
                )
                .await;
            }
        }
        Ok(outcome)
    }
}

async fn parse_output(
    bytes: &[u8],
    invocation: &DriverInvocation,
    control: &DriverControl,
    workspace: &std::path::Path,
) -> Result<WorkerOutcome, NodeRunnerError> {
    let value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(_) => {
            return fail(
                control,
                WorkerErrorCode::Malformed,
                "script stdout must contain one JSON value",
            )
            .await;
        }
    };
    let outcome = match invocation
        .response
        .parse_agent_value(value)
        .and_then(|outcome| {
            invocation
                .response
                .validate_filepaths(&outcome, invocation.filepaths(workspace))?;
            Ok(outcome)
        }) {
        Ok(outcome) => outcome,
        Err(error) => {
            return fail(
                control,
                WorkerErrorCode::Malformed,
                &redact(
                    &format!(
                        "script output violates declared schema: {}",
                        error.diagnostic()
                    ),
                    &invocation.environment,
                ),
            )
            .await;
        }
    };
    let event = RunEvent::NodeCompleted {
        completion: NodeCompletion {
            reference: invocation.node.reference.clone(),
            outcome,
        },
    };
    match (validate_event(&event), event) {
        (Ok(()), RunEvent::NodeCompleted { completion }) => Ok(completion.outcome),
        _ => {
            fail(
                control,
                WorkerErrorCode::Malformed,
                "script output exceeds the 1 MiB durable event limit",
            )
            .await
        }
    }
}

type ScriptTransfer = Result<Vec<u8>, (WorkerErrorCode, &'static str)>;

enum ScriptIoError {
    Transfer((WorkerErrorCode, &'static str)),
    Log(NodeRunnerError),
}

struct ScriptOutput {
    process: crate::execution::process::ProcessSessionOutput,
    transfer: ScriptTransfer,
}

struct ScriptLaunch {
    command: ProcessSessionCommand,
    files: Option<Arc<ProviderExecutionFiles>>,
}

async fn run_process(
    launch: ScriptLaunch,
    input: &[u8],
    invocation: &DriverInvocation,
    control: &DriverControl,
) -> Result<ScriptOutput, NodeRunnerError> {
    let (stderr_tx, stderr_rx) = tokio::sync::mpsc::channel(1);
    let runner = match &launch.files {
        Some(files) => {
            files.begin_process();
            files.runner
        }
        None => LocalProcessRunner::new(),
    };
    let mut process = runner
        .open_with_stderr(launch.command, control.cancellation(), stderr_tx)
        .await
        .map_err(|error| {
            if error.launch_evidence() == ProcessLaunchEvidence::MayHaveStarted {
                NodeRunnerError::CleanupUnconfirmed
            } else {
                if let Some(files) = &launch.files {
                    files.process_reaped();
                }
                NodeRunnerError::DriverDetail(redact(
                    &format!("script launch failed: {error}"),
                    &invocation.environment,
                ))
            }
        })?;
    let stdout = process.detach_stdout();
    let stderr = stderr::read(stderr_rx, &invocation.environment, control).fuse();
    tokio::pin!(stderr);
    let transfer = async {
        send_process_input(&mut process, input).await.map_err(|_| {
            ScriptIoError::Transfer((
                WorkerErrorCode::Crash,
                "script stdin did not accept complete JSON input",
            ))
        })
    };
    let exchange = tokio::try_join!(
        transfer,
        async { read_stdout(stdout).await.map_err(ScriptIoError::Transfer) },
        async { (&mut stderr).await.map_err(ScriptIoError::Log) },
    );
    // A failed input/output transfer must not drop the current stderr frame. Keep draining
    // it while cleanup stops the child, without polling an already completed reader again.
    let (completion, diagnostics) = tokio::join!(
        async {
            if exchange.is_ok() {
                process.wait().await
            } else {
                process.release().await
            }
        },
        async {
            if stderr.is_terminated() {
                Ok(())
            } else {
                stderr.await
            }
        },
    );
    let completion = completion.map_err(|_| NodeRunnerError::CleanupUnconfirmed)?;
    if !completion.cleanup.proves_tree_empty() {
        return Err(NodeRunnerError::CleanupUnconfirmed);
    }
    if let Some(files) = &launch.files {
        files.process_reaped();
    }
    if control.is_cancelled() || completion.cancelled {
        return Err(NodeRunnerError::Cancelled);
    }
    diagnostics?;
    let transfer = match exchange {
        Ok(((), bytes, ())) => Ok(bytes),
        Err(ScriptIoError::Transfer(failure)) => Err(failure),
        Err(ScriptIoError::Log(error)) => return Err(error),
    };
    Ok(ScriptOutput {
        process: completion,
        transfer,
    })
}

fn process_failure(
    output: &crate::execution::process::ProcessSessionOutput,
) -> Option<(WorkerErrorCode, &'static str)> {
    if output.timed_out {
        return Some((WorkerErrorCode::Timeout, "script execution timed out"));
    }
    if output.exit_code != Some(0) || output.post_launch_error.is_some() {
        return Some((WorkerErrorCode::Crash, "script process failed"));
    }
    None
}

async fn read_stdout(
    mut stdout: ProcessStdout,
) -> Result<Vec<u8>, (WorkerErrorCode, &'static str)> {
    let mut bytes = Vec::new();
    while let Some(chunk) = stdout.recv().await {
        let chunk = chunk.as_slice();
        if chunk.len() > MAX_PROCESS_MESSAGE_BYTES.saturating_sub(bytes.len()) {
            return Err((WorkerErrorCode::Malformed, "script output exceeds 8 MiB"));
        }
        bytes.extend_from_slice(chunk);
    }
    Ok(bytes)
}

fn redact(text: &str, environment: &ResolvedEnvironment) -> String {
    let redactions = environment
        .iter()
        .flat_map(|(_, value)| {
            // Serde's rejected string values use Rust debug escaping in schema diagnostics.
            let quoted = format!("{value:?}");
            [value.to_owned(), quoted[1..quoted.len() - 1].to_owned()]
        })
        .collect::<Vec<_>>();
    safe_provider_text(text, &redactions)
}

async fn log(control: &DriverControl, message: &str) -> Result<(), NodeRunnerError> {
    control
        .emit_final(LiveOutput::new(
            LiveOutputStream::Error,
            bounded_log_text(message.to_owned(), 8 * 1024),
        )?)
        .await
}

async fn fail(
    control: &DriverControl,
    code: WorkerErrorCode,
    message: &str,
) -> Result<WorkerOutcome, NodeRunnerError> {
    log(control, message).await?;
    Ok(match code {
        WorkerErrorCode::Malformed => WorkerOutcome::malformed(),
        code => WorkerOutcome::declared_failure(code),
    })
}

#[async_trait]
impl SessionFactory for ScriptAdapter {
    async fn open(
        &self,
        invocation: &NodeInvocation,
        _environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        if !matches!(invocation.binding, NodeRuntimeBinding::Script { .. }) {
            return Err(NodeRunnerError::InvalidRole);
        }
        Ok(Arc::new(StatelessSession::default()))
    }
}

#[async_trait]
impl NodeDriver for ScriptAdapter {
    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        control
            .record_token_usage(Some(TokenUsageDelta {
                input_tokens: Default::default(),
                output_tokens: Default::default(),
                cache_read_input_tokens: Some(Default::default()),
                cache_creation_input_tokens: Some(Default::default()),
            }))
            .await?;
        let timer = super::timing::ExecutionTiming::start()?;
        let outcome = self.execute(&invocation, &control).await;
        if let Ok(outcome) = &outcome {
            let redactions =
                redaction_values(invocation.environment.iter().map(|(_, value)| value));
            report_verifier_result(outcome, &redactions, &control).await?;
        }
        super::timing::publish(
            &control,
            timer.finish(
                "script_timing",
                outcome
                    .as_ref()
                    .is_ok_and(|outcome| outcome.error_code().is_none()),
            ),
        )
        .await?;
        outcome
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod environment_tests;
