use std::io;

use tokio::process::Command;
use tokio::time::{Duration, Instant, sleep, timeout_at};

use super::{PROCESS_TREE_CLEANUP_TIMEOUT, io_error_detail};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessContainment {
    ProcessGroup,
    #[cfg(target_os = "linux")]
    WorkerUid {
        uid: u32,
        gid: u32,
    },
    #[cfg(target_os = "linux")]
    WorkerGroup {
        uid: u32,
        gid: u32,
        group: u32,
    },
}

/// Immutable membership used to find descendants after they detach from a process group.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WorkerMembership {
    Uid(u32),
    SupplementaryGroup(u32),
}

impl ProcessContainment {
    #[cfg(target_os = "linux")]
    pub(super) const fn membership(self) -> Option<WorkerMembership> {
        match self {
            Self::ProcessGroup => None,
            Self::WorkerUid { uid, .. } => Some(WorkerMembership::Uid(uid)),
            Self::WorkerGroup { group, .. } => Some(WorkerMembership::SupplementaryGroup(group)),
        }
    }

    #[cfg(unix)]
    pub(super) const fn worker_identity(self) -> Option<(u32, u32, Option<u32>)> {
        #[cfg(target_os = "linux")]
        match self {
            Self::WorkerUid { uid, gid } => return Some((uid, gid, None)),
            Self::WorkerGroup { uid, gid, group } => return Some((uid, gid, Some(group))),
            Self::ProcessGroup => {}
        }
        None
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProcessCleanupEvidence {
    #[default]
    NotRequired,
    Reaped,
    TimedOut,
}

impl ProcessCleanupEvidence {
    #[must_use]
    pub const fn proves_tree_empty(self) -> bool {
        matches!(self, Self::NotRequired | Self::Reaped)
    }
}

pub struct TerminationOutcome {
    pub exit_status: Option<std::process::ExitStatus>,
    pub cleanup: ProcessCleanupEvidence,
    pub error: Option<String>,
}

pub struct CleanupOutcome {
    pub cleanup: ProcessCleanupEvidence,
    pub error: Option<String>,
}

pub struct ProcessTreeRegistration {
    authority: Option<super::authority::Registration>,
    #[cfg(windows)]
    job: Option<usize>,
    #[cfg(unix)]
    containment: ProcessContainment,
    #[cfg(target_os = "linux")]
    supervisor: Option<super::tree_supervisor::Registration>,
}

impl ProcessTreeRegistration {
    #[cfg(windows)]
    fn take_job(&mut self) -> usize {
        self.job.take().expect("process job is registered")
    }
}

#[cfg(windows)]
impl Drop for ProcessTreeRegistration {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            super::platform_windows::close_job(job);
        }
    }
}

#[derive(Debug)]
pub struct ProcessTreeHandle {
    authority: Option<super::authority::Registration>,
    #[cfg(unix)]
    process_group_id: Option<i32>,
    #[cfg(unix)]
    containment: ProcessContainment,

    #[cfg(windows)]
    job: usize,
    #[cfg(target_os = "linux")]
    supervisor: Option<super::tree_supervisor::Supervisor>,
}
impl ProcessTreeHandle {
    #[must_use]
    pub const fn requires_explicit_cleanup_evidence(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.supervisor.is_some() || self.containment.membership().is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }
}

impl Drop for ProcessTreeHandle {
    fn drop(&mut self) {
        if self.authority.is_some()
            && matches!(process_tree_has_live_members(self), Ok(false))
            && let Some(authority) = &mut self.authority
        {
            let _ = authority.retire();
        }
        #[cfg(windows)]
        super::platform_windows::close_job(self.job);
    }
}

pub fn register_process_tree_for(
    containment: ProcessContainment,
) -> Result<ProcessTreeRegistration, io::Error> {
    #[cfg(unix)]
    super::platform_unix::register_process_tree(containment)?;
    #[cfg(not(unix))]
    let _ = containment;
    #[cfg(windows)]
    {
        Ok(ProcessTreeRegistration {
            job: Some(super::platform_windows::create_kill_on_close_job()?),
            authority: None,
        })
    }
    #[cfg(not(windows))]
    {
        Ok(ProcessTreeRegistration {
            authority: None,
            #[cfg(unix)]
            containment,
            #[cfg(target_os = "linux")]
            supervisor: None,
        })
    }
}

/// A failed spawn never executes native provider code; retire its provisional ownership.
pub(super) fn retire_failed_spawn(registration: &mut ProcessTreeRegistration) -> io::Result<()> {
    if let Some(authority) = &mut registration.authority {
        authority.retire()?;
    }
    Ok(())
}

pub fn capture_process_tree(
    mut registration: ProcessTreeRegistration,
    child: &mut tokio::process::Child,
) -> Result<ProcessTreeHandle, io::Error> {
    #[cfg(unix)]
    {
        if let Some(authority) = &mut registration.authority
            && let Some(pid) = child.id()
        {
            authority.capture(pid, None)?;
        }
        Ok(ProcessTreeHandle {
            authority: registration.authority.take(),
            process_group_id: child.id().and_then(|value| i32::try_from(value).ok()),
            containment: registration.containment,
            #[cfg(target_os = "linux")]
            supervisor: registration
                .supervisor
                .take()
                .map(super::tree_supervisor::Registration::capture),
        })
    }

    #[cfg(windows)]
    {
        let job = registration.job.expect("process job is registered");
        super::platform_windows::assign_process_tree(job, child, registration.authority.as_mut())?;
        Ok(ProcessTreeHandle {
            authority: registration.authority.take(),
            job: registration.take_job(),
        })
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = registration;
        let _ = child;
        Ok(ProcessTreeHandle { authority: None })
    }
}

pub async fn terminate_process_tree(
    handle: &ProcessTreeHandle,
    child: &mut tokio::process::Child,
) -> TerminationOutcome {
    let mut errors = kill_process_tree(handle, child);
    let cleanup_deadline = Instant::now() + PROCESS_TREE_CLEANUP_TIMEOUT;
    match timeout_at(cleanup_deadline, child.wait()).await {
        Ok(Ok(status)) => {
            let cleanup = await_group_exit(handle, cleanup_deadline).await;
            errors.extend(cleanup.error);
            let exit_status = command_exit_status(handle, status)
                .map_err(|error| {
                    errors.push(io_error_detail("process root status unavailable", &error))
                })
                .ok();
            TerminationOutcome {
                exit_status,
                cleanup: cleanup.cleanup,
                error: join_errors(errors),
            }
        }
        Ok(Err(error)) => {
            errors.push(io_error_detail("process cleanup wait failed", &error));
            termination_without_status(handle, cleanup_deadline, errors).await
        }
        Err(_) => {
            errors.push("process cleanup wait timed out".to_owned());
            termination_without_status(handle, cleanup_deadline, errors).await
        }
    }
}

#[cfg(unix)]
pub fn configure_process(command: &mut Command, containment: ProcessContainment) {
    super::platform_unix::configure_process(command, containment);
}
#[cfg(windows)]
pub fn configure_process(command: &mut Command, _containment: ProcessContainment) {
    super::platform_windows::configure_process_group(command);
}

#[cfg(all(not(unix), not(windows)))]
pub fn configure_process(_command: &mut Command, _containment: ProcessContainment) {}

#[cfg(unix)]
fn kill_process_tree(handle: &ProcessTreeHandle, child: &mut tokio::process::Child) -> Vec<String> {
    #[cfg(target_os = "linux")]
    if let Some(supervisor) = &handle.supervisor {
        return supervisor
            .stop()
            .err()
            .map(|error| io_error_detail("process supervisor stop failed", &error))
            .into_iter()
            .collect();
    }
    super::platform_unix::kill_process_tree(handle.process_group_id, handle.containment, child)
}

#[cfg(windows)]
fn kill_process_tree(handle: &ProcessTreeHandle, child: &mut tokio::process::Child) -> Vec<String> {
    super::platform_windows::kill_process_tree(handle.job, child)
}

#[cfg(all(not(unix), not(windows)))]
fn kill_process_tree(
    _handle: &ProcessTreeHandle,
    child: &mut tokio::process::Child,
) -> Vec<String> {
    child.start_kill().map_or_else(
        |error| vec![io_error_detail("process termination failed", &error)],
        |()| Vec::new(),
    )
}

pub fn process_tree_has_live_members(handle: &ProcessTreeHandle) -> Result<bool, io::Error> {
    #[cfg(target_os = "linux")]
    if let Some(supervisor) = &handle.supervisor {
        return supervisor.status().map(|status| status.is_none());
    }
    #[cfg(unix)]
    {
        #[cfg(target_os = "linux")]
        if let Some(membership) = handle.containment.membership() {
            return super::platform_unix::worker_has_live_members(membership);
        }
        let Some(process_group_id) = handle.process_group_id else {
            return Ok(false);
        };
        super::platform_unix::process_group_has_live_members(process_group_id)
    }

    #[cfg(windows)]
    {
        super::platform_windows::job_has_live_members(handle.job)
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = handle;
        Ok(false)
    }
}

#[cfg(unix)]
async fn await_group_exit(handle: &ProcessTreeHandle, deadline: Instant) -> CleanupOutcome {
    #[cfg(target_os = "linux")]
    if let Some(supervisor) = &handle.supervisor {
        loop {
            match supervisor.status() {
                Ok(Some(_)) => {
                    return CleanupOutcome {
                        cleanup: ProcessCleanupEvidence::Reaped,
                        error: None,
                    };
                }
                Ok(None) => {}
                Err(error) => return cleanup_failure("process supervisor cleanup failed", &error),
            }
            if Instant::now() >= deadline {
                return cleanup_timeout();
            }
            sleep(Duration::from_millis(10)).await;
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(membership) = handle.containment.membership() {
        return await_worker_exit(membership, deadline).await;
    }
    let Some(process_group_id) = handle.process_group_id else {
        return CleanupOutcome {
            cleanup: ProcessCleanupEvidence::Reaped,
            error: None,
        };
    };
    await_process_group_exit(process_group_id, deadline).await
}

#[cfg(windows)]
async fn await_group_exit(handle: &ProcessTreeHandle, deadline: Instant) -> CleanupOutcome {
    await_process_tree_exit(handle, deadline).await
}

#[cfg(all(not(unix), not(windows)))]
async fn await_group_exit(_handle: &ProcessTreeHandle, _deadline: Instant) -> CleanupOutcome {
    CleanupOutcome {
        cleanup: ProcessCleanupEvidence::Reaped,
        error: None,
    }
}

#[cfg(unix)]
async fn await_process_group_exit(process_group_id: i32, deadline: Instant) -> CleanupOutcome {
    loop {
        #[cfg(target_os = "linux")]
        if let Err(error) = super::platform_unix::reap_process_group_children(process_group_id) {
            return cleanup_failure("process group child reap failed", &error);
        }
        match super::platform_unix::process_group_has_live_members(process_group_id) {
            Ok(false) => {
                return CleanupOutcome {
                    cleanup: ProcessCleanupEvidence::Reaped,
                    error: None,
                };
            }
            Ok(true) => {}
            Err(error) => return cleanup_failure("process group inspection failed", &error),
        }
        if Instant::now() >= deadline {
            return cleanup_timeout();
        }
        sleep(Duration::from_millis(10)).await;
    }
}
/// Confirms that an exclusively owned hosted identity has no surviving command descendants.
pub(crate) async fn cleanup_process_domain(
    containment: ProcessContainment,
) -> ProcessCleanupEvidence {
    #[cfg(target_os = "linux")]
    if let Some(membership) = containment.membership() {
        return await_worker_exit(membership, Instant::now() + PROCESS_TREE_CLEANUP_TIMEOUT)
            .await
            .cleanup;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = containment;
    // A process-group-only or unsupported boundary cannot prove an entire hosted identity empty.
    ProcessCleanupEvidence::TimedOut
}

#[cfg(target_os = "linux")]
async fn await_worker_exit(membership: WorkerMembership, deadline: Instant) -> CleanupOutcome {
    loop {
        match super::platform_unix::reap_and_kill_worker_processes(membership) {
            Ok(false) => {
                return CleanupOutcome {
                    cleanup: ProcessCleanupEvidence::Reaped,
                    error: None,
                };
            }
            Ok(true) => {}
            Err(error) => return cleanup_failure("worker containment cleanup failed", &error),
        }
        if Instant::now() >= deadline {
            return cleanup_timeout();
        }
        sleep(Duration::from_millis(10)).await;
    }
}

#[cfg(windows)]
async fn await_process_tree_exit(handle: &ProcessTreeHandle, deadline: Instant) -> CleanupOutcome {
    loop {
        match process_tree_has_live_members(handle) {
            Ok(false) => {
                return CleanupOutcome {
                    cleanup: ProcessCleanupEvidence::Reaped,
                    error: None,
                };
            }
            Ok(true) => {}
            Err(error) => return cleanup_failure("Windows job inspection failed", &error),
        }
        if Instant::now() >= deadline {
            return cleanup_timeout();
        }
        sleep(Duration::from_millis(10)).await;
    }
}

fn cleanup_failure(operation: &'static str, error: &io::Error) -> CleanupOutcome {
    CleanupOutcome {
        cleanup: ProcessCleanupEvidence::TimedOut,
        error: Some(io_error_detail(operation, error)),
    }
}

fn cleanup_timeout() -> CleanupOutcome {
    CleanupOutcome {
        cleanup: ProcessCleanupEvidence::TimedOut,
        error: Some("process cleanup timed out".to_owned()),
    }
}

async fn termination_without_status(
    handle: &ProcessTreeHandle,
    cleanup_deadline: Instant,
    mut errors: Vec<String>,
) -> TerminationOutcome {
    let cleanup = await_group_exit(handle, cleanup_deadline).await;
    errors.extend(cleanup.error);
    TerminationOutcome {
        exit_status: None,
        cleanup: cleanup.cleanup,
        error: join_errors(errors),
    }
}

fn join_errors(errors: Vec<String>) -> Option<String> {
    (!errors.is_empty()).then(|| errors.join("; "))
}

#[cfg(test)]
#[path = "platform/tests.rs"]
mod tests;

pub(super) fn prepare_supervisor(
    command: &mut Command,
    registration: &mut ProcessTreeRegistration,
    workspace: &std::path::Path,
) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    let track = registration.containment == ProcessContainment::ProcessGroup;
    #[cfg(not(target_os = "linux"))]
    let track = true;
    if track {
        let authority = super::authority::Registration::prepare()?;
        authority.configure(command)?;
        registration.authority = Some(authority);
    }
    #[cfg(target_os = "linux")]
    if registration.containment == ProcessContainment::ProcessGroup {
        let mut supervisor = super::tree_supervisor::Registration::new(workspace)?;
        if let Some(authority) = &registration.authority {
            supervisor.retain(authority.lease()?);
        }
        supervisor.configure(command);
        registration.supervisor = Some(supervisor);
        return Ok(true);
    }
    let _ = (command, registration, workspace);
    Ok(false)
}

/// Trusted workspace commands need the local subreaper's lease lifetime without
/// publishing a provider identity. Other commands retain their normal containment.
pub(crate) fn prepare_workspace_supervisor(
    command: &mut Command,
    registration: &mut ProcessTreeRegistration,
    workspace: Option<&std::path::Path>,
) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    if let Some(workspace) = workspace
        && registration.containment == ProcessContainment::ProcessGroup
        && let Some(supervisor) =
            super::tree_supervisor::Registration::for_leased_workspace(workspace)?
    {
        supervisor.configure(command);
        registration.supervisor = Some(supervisor);
        return Ok(true);
    }
    let _ = (command, registration, workspace);
    Ok(false)
}

pub(super) fn command_exit_status(
    handle: &ProcessTreeHandle,
    status: std::process::ExitStatus,
) -> io::Result<std::process::ExitStatus> {
    #[cfg(target_os = "linux")]
    if let Some(supervisor) = &handle.supervisor {
        return supervisor
            .status()?
            .ok_or_else(|| io::Error::other("process supervisor did not publish root status"));
    }
    let _ = handle;
    Ok(status)
}
