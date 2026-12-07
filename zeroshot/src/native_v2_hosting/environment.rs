//! Run-owned preparation. Services belong to the run, never to an individual agent command.
#[cfg(all(test, target_os = "linux"))]
pub(super) mod tests;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::sync::Mutex as AsyncMutex;

use crate::execution::process::{HostedProcessIdentity, platform};
use crate::native_v2_platform::{
    CapsuleAllocationUnavailable, CapsuleCleanupUnavailable, PreparationProgress,
};
use crate::native_v2_platform::hook_output as output;
use crate::native_v2_portable_controller::TEARDOWN_TIMEOUT;

const HOOK_TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy)]
pub(super) enum HookPhase {
    Setup,
    Startup,
    Teardown,
}

impl HookPhase {
    fn name(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::Startup => "startup",
            Self::Teardown => "teardown",
        }
    }
    fn failure(self) -> CapsuleAllocationUnavailable {
        match self {
            Self::Setup => CapsuleAllocationUnavailable::EnvironmentSetup,
            Self::Startup => CapsuleAllocationUnavailable::EnvironmentStartup,
            Self::Teardown => CapsuleAllocationUnavailable::Runtime,
        }
    }
    fn timeout(self) -> (Duration, &'static str) {
        match self {
            Self::Setup | Self::Startup => (HOOK_TIMEOUT, "15 minute"),
            Self::Teardown => (TEARDOWN_TIMEOUT, "60 second"),
        }
    }
}

/// Registered before waiting on a hook; dropping allocation retains cleanup authority here.
type OutputTask =
    Arc<AsyncMutex<Option<tokio::task::JoinHandle<Result<(), CapsuleAllocationUnavailable>>>>>;

#[derive(Default)]
pub(super) struct EnvironmentProcesses {
    processes: Mutex<Vec<Arc<HookProcess>>>,
    output: Mutex<Vec<OutputTask>>,
    teardown: Mutex<Option<PendingTeardown>>,
    /// Settling and teardown in an owned task; a cancelled caller leaves it for the next cleanup.
    teardown_task:
        AsyncMutex<Option<tokio::task::JoinHandle<Result<(), CapsuleCleanupUnavailable>>>>,
}

/// The attempt's teardown with the values its hooks received; credentials are not resolved again.
pub(super) struct PendingTeardown {
    pub script: String,
    pub directory: PathBuf,
    pub identity: HostedProcessIdentity,
    pub environment: BTreeMap<String, String>,
    pub progress: Arc<dyn PreparationProgress>,
    pub redactions: Vec<String>,
}

struct HookProcess {
    child: AsyncMutex<Child>,
    tree: platform::ProcessTreeHandle,
    active: AtomicBool,
}

pub(super) struct HookRequest<'a> {
    pub phase: HookPhase,
    pub script: Option<&'a str>,
    pub directory: &'a Path,
    pub identity: HostedProcessIdentity,
    pub environment: &'a BTreeMap<String, String>,
    pub progress: &'a Arc<dyn PreparationProgress>,
    pub redactions: &'a [String],
}

impl EnvironmentProcesses {
    pub async fn run(&self, request: HookRequest<'_>) -> Result<(), CapsuleAllocationUnavailable> {
        let Some(script) = request.script.filter(|script| !script.trim().is_empty()) else {
            return Ok(());
        };
        let phase = request.phase;
        if !cfg!(target_os = "linux") {
            return Err(phase.failure());
        }
        let started = request
            .progress
            .log(&format!("Environment {} started", phase.name()))
            .await;
        // Teardown still runs when the run's log sink has closed.
        if !matches!(phase, HookPhase::Teardown) {
            started?;
        }
        let Ok((process, output)) = self.spawn(&request, script) else {
            return Err(report_failure(&request, "could not launch Bash").await);
        };
        let Ok(outcome) = process.wait(phase).await else {
            return Err(report_failure(&request, "cleanup could not be confirmed").await);
        };
        // Startup services keep their output pipes; run cleanup drains them.
        if !matches!(phase, HookPhase::Startup) {
            finish_tasks(output).await.map_err(|_| phase.failure())?;
        }
        report_outcome(outcome, &request).await
    }

    /// Replaces the armed teardown; startup arms it again with the values that setup lacked.
    pub fn arm_teardown(&self, teardown: PendingTeardown) {
        *self
            .teardown
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(teardown);
    }

    /// Settles an interrupted setup or startup script, as local preparation does, then runs the
    /// armed teardown at most once while startup services still run. Its outcome is only logged.
    /// A force-stop or deadline that cancels this caller leaves a started teardown running, and
    /// the next cleanup waits for it instead of killing it.
    pub async fn tear_down(
        self: &Arc<Self>,
        workspace_current: bool,
    ) -> Result<(), CapsuleCleanupUnavailable> {
        let mut slot = self.teardown_task.lock().await;
        let task = slot.get_or_insert_with(|| {
            let processes = Arc::clone(self);
            tokio::spawn(async move { processes.settle_and_tear_down(workspace_current).await })
        });
        let result = task.await.unwrap_or(Err(CapsuleCleanupUnavailable));
        *slot = None;
        result
    }

    async fn settle_and_tear_down(
        &self,
        workspace_current: bool,
    ) -> Result<(), CapsuleCleanupUnavailable> {
        let settled = self.cleanup().await;
        let pending = self
            .teardown
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(teardown) = pending else {
            return settled;
        };
        let skipped = if settled.is_err() {
            Some("could not start because preparation cleanup was unconfirmed")
        } else if !workspace_current {
            Some("failed because the run workspace became unavailable")
        } else {
            None
        };
        if let Some(detail) = skipped {
            let _ = teardown
                .progress
                .log(&format!("Environment teardown {detail}"))
                .await;
        } else {
            let _ = self
                .run(HookRequest {
                    phase: HookPhase::Teardown,
                    script: Some(&teardown.script),
                    directory: &teardown.directory,
                    identity: teardown.identity,
                    environment: &teardown.environment,
                    progress: &teardown.progress,
                    redactions: &teardown.redactions,
                })
                .await;
        }
        settled
    }

    fn spawn(
        &self,
        request: &HookRequest<'_>,
        script: &str,
    ) -> Result<(Arc<HookProcess>, Vec<OutputTask>), CapsuleAllocationUnavailable> {
        let fail = || request.phase.failure();
        let registration =
            platform::register_process_tree_for(platform::ProcessContainment::ProcessGroup)
                .map_err(|_| fail())?;
        let mut command = Command::new("/bin/bash");
        command.args([
            "--noprofile",
            "--norc",
            "-e",
            "-o",
            "pipefail",
            "-c",
            script,
        ]);
        command
            .current_dir(request.directory)
            .env_clear()
            .envs(request.environment);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        match request.phase {
            HookPhase::Setup => platform::configure_process(
                &mut command,
                platform::ProcessContainment::ProcessGroup,
            ),
            HookPhase::Startup => {
                request
                    .identity
                    .prepare_command_domain()
                    .map_err(|_| fail())?;
                request.identity.configure_command(&mut command);
            }
            // Teardown joins the domain while startup services still occupy it.
            HookPhase::Teardown => request.identity.configure_command(&mut command),
        }
        let mut child = command.spawn().map_err(|_| fail())?;
        // Linux capture records the child's process group without any fallible operating-system call.
        // Hooks are rejected on other platforms before spawn.
        let tree = platform::capture_process_tree(registration, &mut child)
            .expect("Linux process-tree capture is infallible");
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let process = Arc::new(HookProcess {
            child: AsyncMutex::new(child),
            tree,
            active: AtomicBool::new(true),
        });
        self.processes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(process.clone());
        let redactions = request.redactions.to_vec();
        let log =
            output::HookOutput::new(request.progress.clone(), redactions, request.phase.name());
        let mut tasks: Vec<OutputTask> = Vec::new();
        if let Some(pipe) = stdout {
            tasks.push(Arc::new(AsyncMutex::new(Some(tokio::spawn(
                output::drain(pipe, log.clone()),
            )))));
        }
        if let Some(pipe) = stderr {
            tasks.push(Arc::new(AsyncMutex::new(Some(tokio::spawn(
                output::drain(pipe, log),
            )))));
        }
        self.output
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(tasks.iter().cloned());
        Ok((process, tasks))
    }

    pub async fn cleanup(&self) -> Result<(), CapsuleCleanupUnavailable> {
        let processes = self
            .processes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        for process in processes {
            if !process.active.load(Ordering::Acquire) {
                continue;
            }
            let mut child = process.child.lock().await;
            if !platform::terminate_process_tree(&process.tree, &mut child)
                .await
                .cleanup
                .proves_tree_empty()
            {
                return Err(CapsuleCleanupUnavailable);
            }
            process.active.store(false, Ordering::Release);
        }
        Ok(())
    }

    pub async fn finish_output(&self) -> Result<(), CapsuleCleanupUnavailable> {
        let tasks = self
            .output
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        finish_tasks(tasks).await
    }
}

async fn finish_tasks(tasks: Vec<OutputTask>) -> Result<(), CapsuleCleanupUnavailable> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut complete = true;
    for owned in tasks {
        let mut slot = owned.lock().await;
        let Some(task) = slot.as_mut() else {
            continue;
        };
        match tokio::time::timeout_at(deadline, &mut *task).await {
            Ok(Ok(Ok(()))) => {}
            Ok(_) => complete = false,
            Err(_) => {
                task.abort();
                let _ = task.await;
                complete = false;
            }
        }
        // The handle stays registered across cancellation of this cleanup future.
        slot.take();
    }
    if complete {
        Ok(())
    } else {
        Err(CapsuleCleanupUnavailable)
    }
}

impl HookProcess {
    async fn wait(&self, phase: HookPhase) -> Result<HookOutcome, CapsuleAllocationUnavailable> {
        let mut child = self.child.lock().await;
        let outcome = tokio::time::timeout(phase.timeout().0, child.wait()).await;
        let outcome = match outcome {
            Ok(Ok(status)) => HookOutcome::Exited(status),
            Ok(Err(_)) => HookOutcome::Unavailable,
            Err(_) => HookOutcome::Timeout,
        };
        if !matches!(phase, HookPhase::Startup) || !outcome.success() {
            let cleanup = platform::terminate_process_tree(&self.tree, &mut child).await;
            if !cleanup.cleanup.proves_tree_empty() {
                return Err(phase.failure());
            }
        }
        // Startup services remain owned by the run's Environment identity after this shell is reaped.
        self.active.store(false, Ordering::Release);
        Ok(outcome)
    }
}

enum HookOutcome {
    Exited(std::process::ExitStatus),
    Unavailable,
    Timeout,
}
impl HookOutcome {
    fn success(&self) -> bool {
        matches!(self, Self::Exited(status) if status.success())
    }
}

async fn report_outcome(
    outcome: HookOutcome,
    request: &HookRequest<'_>,
) -> Result<(), CapsuleAllocationUnavailable> {
    let name = request.phase.name();
    let detail = match &outcome {
        HookOutcome::Exited(status) if status.success() => format!("Environment {name} completed"),
        HookOutcome::Exited(status) => format!("Environment {name} failed: {status}"),
        HookOutcome::Unavailable => format!("Environment {name} process became unavailable"),
        HookOutcome::Timeout => format!(
            "Environment {name} exceeded the {} timeout",
            request.phase.timeout().1
        ),
    };
    request.progress.log(&detail).await?;
    if outcome.success() {
        Ok(())
    } else {
        Err(request.phase.failure())
    }
}

async fn report_failure(request: &HookRequest<'_>, detail: &str) -> CapsuleAllocationUnavailable {
    let name = request.phase.name();
    let _ = request
        .progress
        .log(&format!("Environment {name} {detail}"))
        .await;
    request.phase.failure()
}

pub(super) fn tools_directory(run_root: &Path) -> PathBuf {
    run_root.join("tools")
}

pub(super) fn search_path(run_root: &Path, base: &str) -> String {
    format!("{}:{base}", tools_directory(run_root).join("bin").display())
}

pub(super) fn prepare_environment(
    run_root: &Path,
    runtime_home: &Path,
    identity: HostedProcessIdentity,
    phase: HookPhase,
) -> Result<PathBuf, CapsuleAllocationUnavailable> {
    prepare_tools(run_root, Some(identity))?;
    match phase {
        HookPhase::Setup => {
            let home = runtime_home.join("setup-home");
            crate::execution::platform::create_private_directory(&home)
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
            Ok(home)
        }
        HookPhase::Startup | HookPhase::Teardown => identity
            .prepare_private_home(runtime_home)
            .map_err(|_| CapsuleAllocationUnavailable::Runtime),
    }
}

pub(super) fn prepare_tools(
    run_root: &Path,
    identity: Option<HostedProcessIdentity>,
) -> Result<(), CapsuleAllocationUnavailable> {
    let tools = tools_directory(run_root);
    for directory in [&tools, &tools.join("bin")] {
        std::fs::create_dir_all(directory).map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        #[cfg(unix)]
        if let Some(identity) = identity {
            std::os::unix::fs::chown(directory, Some(identity.uid()), Some(identity.gid()))
                .map_err(|_| CapsuleAllocationUnavailable::Runtime)?;
        }
    }
    #[cfg(not(unix))]
    let _ = identity;
    Ok(())
}
