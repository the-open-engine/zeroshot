use std::io;

use tokio::process::Command;

use super::platform::ProcessContainment;
#[cfg(target_os = "linux")]
use super::platform::WorkerMembership;

pub(super) fn register_process_tree(containment: ProcessContainment) -> Result<(), io::Error> {
    #[cfg(target_os = "linux")]
    {
        register_linux_subreaper()?;
        if let Some(membership) = containment.membership() {
            validate_linux_worker_boundary(membership)?;
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = containment;
    Ok(())
}

pub(super) fn configure_process(command: &mut Command, containment: ProcessContainment) {
    unsafe {
        command.pre_exec(move || {
            if libc::setpgid(0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            if let Some((uid, gid, group)) = containment.worker_identity() {
                configure_linux_worker(uid, gid, group)?;
            }
            #[cfg(not(target_os = "linux"))]
            if containment.worker_identity().is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "dedicated worker identity requires Linux",
                ));
            }
            Ok(())
        });
    }
}

pub(super) fn kill_process_tree(
    process_group_id: Option<i32>,
    containment: ProcessContainment,
    child: &mut tokio::process::Child,
) -> Vec<String> {
    #[cfg(target_os = "linux")]
    let worker_termination = containment
        .membership()
        .map_or(Ok(()), kill_linux_worker_processes);
    #[cfg(not(target_os = "linux"))]
    let worker_termination = {
        let _ = containment;
        Ok(())
    };
    kill_process_tree_with(
        process_group_id,
        worker_termination,
        kill_process_group,
        || child.start_kill(),
    )
}

fn kill_process_tree_with(
    process_group_id: Option<i32>,
    worker_termination: Result<(), io::Error>,
    mut kill_group: impl FnMut(i32) -> Result<(), io::Error>,
    mut kill_root: impl FnMut() -> Result<(), io::Error>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if let Err(error) = worker_termination {
        errors.push(super::io_error_detail(
            "worker process termination failed",
            &error,
        ));
    }
    let Some(process_group_id) = process_group_id else {
        if let Err(error) = kill_root() {
            errors.push(super::io_error_detail(
                "root process termination failed",
                &error,
            ));
        }
        return errors;
    };
    if let Err(error) = kill_group(process_group_id) {
        if !group_has_nothing_to_signal(&error, EXITED_MEMBERS_REFUSE_SIGNALS) {
            errors.push(super::io_error_detail(
                "process group termination failed",
                &error,
            ));
            if let Err(error) = kill_root() {
                errors.push(super::io_error_detail(
                    "root process termination fallback failed",
                    &error,
                ));
            }
        }
    }
    errors
}

fn kill_process_group(process_group_id: i32) -> Result<(), io::Error> {
    unsafe {
        if libc::killpg(process_group_id, libc::SIGKILL) == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(all(unix, not(target_os = "linux"), not(target_os = "macos")))]
fn process_group_exists(process_group_id: i32) -> Result<bool, io::Error> {
    // SAFETY: signal 0 probes process-group existence without delivering a signal.
    unsafe {
        if libc::killpg(process_group_id, 0) == 0 {
            Ok(true)
        } else {
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::ESRCH) => Ok(false),
                Some(libc::EPERM) => Ok(true),
                _ => Err(error),
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn reap_process_group_children(process_group_id: i32) -> Result<(), io::Error> {
    reap_with(ReapTarget::ProcessGroup, || {
        waitpid_result(unsafe {
            libc::waitpid(-process_group_id, std::ptr::null_mut(), libc::WNOHANG)
        })
    })
}

#[cfg(target_os = "linux")]
pub(super) fn reap_and_kill_worker_processes(
    membership: WorkerMembership,
) -> Result<bool, io::Error> {
    let pids = linux_worker_processes(membership)?;
    kill_and_reap_linux_pids_with(&pids, kernel_kill, reap_linux_child)
}

#[cfg(target_os = "linux")]
fn kill_and_reap_linux_pids_with(
    pids: &[i32],
    kill: impl FnMut(i32) -> Result<(), io::Error>,
    mut reap: impl FnMut(i32) -> Result<(), io::Error>,
) -> Result<bool, io::Error> {
    kill_linux_pids(pids, kill)?;
    for pid in pids {
        reap(*pid)?;
    }
    Ok(!pids.is_empty())
}

#[cfg(target_os = "linux")]
pub(super) fn worker_has_live_members(membership: WorkerMembership) -> Result<bool, io::Error> {
    Ok(!linux_worker_processes(membership)?.is_empty())
}

#[cfg(target_os = "linux")]
pub(super) fn process_group_has_live_members(process_group_id: i32) -> Result<bool, io::Error> {
    for entry in std::fs::read_dir("/proc")? {
        if linux_entry_process_group(entry?)? == Some(process_group_id) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(target_os = "linux")]
fn linux_entry_process_group(entry: std::fs::DirEntry) -> Result<Option<i32>, io::Error> {
    let Some(pid) = linux_entry_pid(&entry) else {
        return Ok(None);
    };
    let Some(stat) =
        resolve_linux_process_read(std::fs::read_to_string(entry.path().join("stat")))?
    else {
        return Ok(None);
    };
    linux_process_group(&stat).map(Some).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid Linux process stat for {pid}"),
        )
    })
}

#[cfg(target_os = "linux")]
fn validate_linux_worker_boundary(membership: WorkerMembership) -> Result<(), io::Error> {
    validate_linux_worker_boundary_with(unsafe { libc::geteuid() }, membership, |membership| {
        Ok(!linux_worker_processes(membership)?.is_empty())
    })
}

#[cfg(target_os = "linux")]
fn validate_linux_worker_boundary_with(
    effective_uid: u32,
    membership: WorkerMembership,
    occupied: impl FnOnce(WorkerMembership) -> Result<bool, io::Error>,
) -> Result<(), io::Error> {
    validate_linux_supervisor(effective_uid)?;
    validate_worker_membership(match membership {
        WorkerMembership::Uid(uid) => uid,
        WorkerMembership::SupplementaryGroup(group) => group,
    })?;
    validate_linux_worker_availability(occupied(membership)?)
}

#[cfg(target_os = "linux")]
fn validate_linux_supervisor(effective_uid: u32) -> Result<(), io::Error> {
    if effective_uid != 0 {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "hosted worker containment requires a root supervisor",
        ))
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn validate_linux_worker_availability(occupied: bool) -> Result<(), io::Error> {
    if occupied {
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "hosted worker membership is already in use",
        ))
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn register_linux_subreaper() -> Result<(), io::Error> {
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut enabled: libc::c_int = 0;
    if unsafe { libc::prctl(libc::PR_GET_CHILD_SUBREAPER, &mut enabled, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    validate_linux_subreaper(enabled)
}

#[cfg(target_os = "linux")]
fn validate_linux_subreaper(enabled: libc::c_int) -> Result<(), io::Error> {
    if enabled == 1 {
        Ok(())
    } else {
        Err(io::Error::other(
            "Linux child subreaper could not be verified",
        ))
    }
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct CapabilityHeader {
    version: u32,
    pid: i32,
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct CapabilityData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

#[cfg(target_os = "linux")]
fn configure_linux_worker(uid: u32, gid: u32, group: Option<u32>) -> Result<(), io::Error> {
    configure_linux_worker_with(&KernelWorkerSecurity, uid, gid, group)
}

#[cfg(target_os = "linux")]
trait LinuxWorkerSecurity {
    fn close_control_descriptors(&self) -> Result<(), io::Error>;
    fn drop_identity(&self, uid: u32, gid: u32, group: Option<u32>) -> Result<(), io::Error>;
    fn clear_privileges(&self) -> Result<(), io::Error>;
    fn verify_identity(&self, uid: u32, gid: u32, group: Option<u32>) -> Result<(), io::Error>;
}

#[cfg(target_os = "linux")]
struct KernelWorkerSecurity;

#[cfg(target_os = "linux")]
impl LinuxWorkerSecurity for KernelWorkerSecurity {
    fn close_control_descriptors(&self) -> Result<(), io::Error> {
        close_control_descriptors()
    }

    fn drop_identity(&self, uid: u32, gid: u32, group: Option<u32>) -> Result<(), io::Error> {
        drop_linux_identity(uid, gid, group)
    }

    fn clear_privileges(&self) -> Result<(), io::Error> {
        clear_linux_privileges()
    }

    fn verify_identity(&self, uid: u32, gid: u32, group: Option<u32>) -> Result<(), io::Error> {
        verify_linux_identity(uid, gid, group)
    }
}

#[cfg(target_os = "linux")]
fn configure_linux_worker_with(
    security: &impl LinuxWorkerSecurity,
    uid: u32,
    gid: u32,
    group: Option<u32>,
) -> Result<(), io::Error> {
    security.close_control_descriptors()?;
    security.drop_identity(uid, gid, group)?;
    security.clear_privileges()?;
    security.verify_identity(uid, gid, group)
}

#[cfg(target_os = "linux")]
fn close_control_descriptors() -> Result<(), io::Error> {
    const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;
    // SAFETY: close_range only changes descriptor flags in the post-fork child.
    let result = unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3 as libc::c_uint,
            libc::c_uint::MAX,
            CLOSE_RANGE_CLOEXEC,
        )
    };
    zero_result(result)
}

#[cfg(target_os = "linux")]
fn drop_linux_identity(uid: u32, gid: u32, group: Option<u32>) -> Result<(), io::Error> {
    const PR_CAP_AMBIENT: libc::c_int = 47;
    const PR_CAP_AMBIENT_CLEAR_ALL: libc::c_ulong = 4;
    let groups = group.as_slice();
    // A writer session keeps this marker through fork, exec and unprivileged user namespaces.
    // Dropped capabilities and no_new_privs prevent the provider from changing its groups.
    // SAFETY: the child is single-threaded after fork and groups remains live for the syscall.
    let failed = unsafe {
        libc::setgroups(groups.len(), groups.as_ptr()) != 0
            || libc::setresgid(gid, gid, gid) != 0
            || libc::setresuid(uid, uid, uid) != 0
            || libc::prctl(
                PR_CAP_AMBIENT,
                PR_CAP_AMBIENT_CLEAR_ALL,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
            ) != 0
    };
    boolean_result(failed)
}

#[cfg(target_os = "linux")]
fn clear_linux_privileges() -> Result<(), io::Error> {
    const LINUX_CAPABILITY_VERSION_3: u32 = 0x2008_0522;
    let header = CapabilityHeader {
        version: LINUX_CAPABILITY_VERSION_3,
        pid: 0,
    };
    let data = [
        CapabilityData {
            effective: 0,
            permitted: 0,
            inheritable: 0,
        },
        CapabilityData {
            effective: 0,
            permitted: 0,
            inheritable: 0,
        },
    ];
    // SAFETY: header and both version-3 data entries remain valid for the syscall duration; prctl
    // mutates only the post-fork child credentials.
    let failed = unsafe {
        libc::syscall(libc::SYS_capset, &header, data.as_ptr()) != 0
            || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
    };
    boolean_result(failed)
}

#[cfg(target_os = "linux")]
fn verify_linux_identity(uid: u32, gid: u32, group: Option<u32>) -> Result<(), io::Error> {
    let mut observed_group = 0;
    // SAFETY: these calls only inspect the post-fork child credentials.
    let (observed_uid, observed_euid, observed_gid, observed_egid, observed_group_count) = unsafe {
        (
            libc::getuid(),
            libc::geteuid(),
            libc::getgid(),
            libc::getegid(),
            match group {
                Some(_) => libc::getgroups(1, &mut observed_group),
                None => libc::getgroups(0, std::ptr::null_mut()),
            },
        )
    };
    let valid = linux_identity_matches(
        (uid, gid, group),
        (observed_uid, observed_euid, observed_gid, observed_egid),
        (observed_group_count, observed_group),
    );
    validate_linux_identity_match(valid)
}

#[cfg(target_os = "linux")]
fn validate_linux_identity_match(valid: bool) -> Result<(), io::Error> {
    if valid {
        Ok(())
    } else {
        Err(io::Error::other(
            "worker identity drop could not be verified",
        ))
    }
}

#[cfg(target_os = "linux")]
fn zero_result(result: libc::c_long) -> Result<(), io::Error> {
    boolean_result(result != 0)
}

#[cfg(target_os = "linux")]
fn boolean_result(failed: bool) -> Result<(), io::Error> {
    if failed {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn kill_linux_worker_processes(membership: WorkerMembership) -> Result<(), io::Error> {
    kill_linux_pids(&linux_worker_processes(membership)?, kernel_kill)
}

#[cfg(target_os = "linux")]
fn kernel_kill(pid: i32) -> Result<(), io::Error> {
    if unsafe { libc::kill(pid, libc::SIGKILL) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn kill_linux_pids(
    pids: &[i32],
    mut kill: impl FnMut(i32) -> Result<(), io::Error>,
) -> Result<(), io::Error> {
    for pid in pids {
        if let Err(error) = kill(*pid) {
            if !process_is_missing(&error) {
                return Err(error);
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn reap_linux_child(pid: i32) -> Result<(), io::Error> {
    reap_with(ReapTarget::Child, || {
        waitpid_result(unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) })
    })
}

#[cfg(target_os = "linux")]
fn reap_with(
    target: ReapTarget,
    mut wait: impl FnMut() -> Result<i32, io::Error>,
) -> Result<(), io::Error> {
    loop {
        let result = wait();
        match reap_action(
            target,
            result.as_ref().copied().unwrap_or(-1),
            result.as_ref().err().and_then(|error| error.raw_os_error()),
        ) {
            ReapAction::Retry => {}
            ReapAction::Complete => return Ok(()),
            ReapAction::Fail => return Err(result.expect_err("failed waitpid has an OS error")),
        }
    }
}

#[cfg(target_os = "linux")]
fn waitpid_result(result: i32) -> Result<i32, io::Error> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReapTarget {
    ProcessGroup,
    Child,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReapAction {
    Retry,
    Complete,
    Fail,
}

#[cfg(target_os = "linux")]
fn reap_action(target: ReapTarget, result: i32, error: Option<i32>) -> ReapAction {
    if result >= 0 {
        return match (target, result) {
            (ReapTarget::ProcessGroup, value) if value > 0 => ReapAction::Retry,
            _ => ReapAction::Complete,
        };
    }
    match error {
        Some(libc::EINTR) => ReapAction::Retry,
        Some(libc::ECHILD) => ReapAction::Complete,
        Some(libc::ESRCH) if target == ReapTarget::Child => ReapAction::Complete,
        _ => ReapAction::Fail,
    }
}

fn process_is_missing(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::ESRCH)
}

/// macOS refuses a signal for a process group whose members have all exited and only wait to be
/// reaped with EPERM. Linux accepts the signal, and both report a group that is gone as ESRCH.
const EXITED_MEMBERS_REFUSE_SIGNALS: bool = cfg!(target_os = "macos");

/// A group that is gone, or that holds only exited members, has nothing left to signal. The
/// cleanup wait after the kill still has to see the group empty, so a live member that refused
/// the signal is reported there.
fn group_has_nothing_to_signal(error: &io::Error, exited_members_refuse_signals: bool) -> bool {
    process_is_missing(error)
        || (exited_members_refuse_signals && error.raw_os_error() == Some(libc::EPERM))
}

#[cfg(target_os = "linux")]
fn validate_worker_membership(identity: u32) -> Result<(), io::Error> {
    if identity == 0 || identity == u32::MAX {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "hosted worker membership must be unprivileged",
        ))
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn linux_identity_matches(
    expected: (u32, u32, Option<u32>),
    observed_identity: (u32, u32, u32, u32),
    observed_group: (i32, u32),
) -> bool {
    let (uid, gid, group) = expected;
    let (observed_uid, observed_euid, observed_gid, observed_egid) = observed_identity;
    observed_uid == uid
        && observed_euid == uid
        && observed_gid == gid
        && observed_egid == gid
        && match group {
            Some(group) => observed_group == (1, group),
            None => observed_group.0 == 0,
        }
}

#[cfg(target_os = "linux")]
fn linux_worker_processes(membership: WorkerMembership) -> Result<Vec<i32>, io::Error> {
    let mut pids = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = linux_entry_pid(&entry) else {
            continue;
        };
        let Some(matches) = linux_process_membership(
            pid,
            std::fs::read_to_string(entry.path().join("status")),
            membership,
        )?
        else {
            continue;
        };
        if matches {
            pids.push(pid);
        }
    }
    Ok(pids)
}

#[cfg(target_os = "linux")]
fn linux_process_membership(
    pid: i32,
    read: io::Result<String>,
    membership: WorkerMembership,
) -> io::Result<Option<bool>> {
    let Some(status) = resolve_linux_process_read(read)? else {
        return Ok(None);
    };
    linux_matches_membership(&status, membership)
        .map(Some)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid Linux process status for {pid}"),
            )
        })
}

#[cfg(target_os = "linux")]
fn resolve_linux_process_read(read: io::Result<String>) -> io::Result<Option<String>> {
    match read {
        Ok(contents) => Ok(Some(contents)),
        // A process may disappear before open (ENOENT) or after open but before read (ESRCH).
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ESRCH) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
fn linux_entry_pid(entry: &std::fs::DirEntry) -> Option<i32> {
    let name = entry.file_name();
    let name = name.to_str()?;
    if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    name.parse().ok()
}

#[cfg(target_os = "linux")]
fn linux_matches_membership(status: &str, membership: WorkerMembership) -> Option<bool> {
    match membership {
        WorkerMembership::Uid(uid) => linux_effective_uid(status).map(|observed| observed == uid),
        WorkerMembership::SupplementaryGroup(group) => {
            let values = status
                .lines()
                .find_map(|line| line.strip_prefix("Groups:"))?;
            values.split_whitespace().try_fold(false, |found, value| {
                Some(found | (value.parse::<u32>().ok()? == group))
            })
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_effective_uid(status: &str) -> Option<u32> {
    let values = status.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    values.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(target_os = "linux")]
fn linux_process_group(stat: &str) -> Option<i32> {
    let after_name = stat.rsplit_once(") ")?.1;
    let mut fields = after_name.split_whitespace();
    let _state = fields.next()?;
    let _parent = fields.next()?;
    fields.next()?.parse().ok()
}

/// `PROC_PGRP_ONLY` from `<sys/proc_info.h>`.
#[cfg(target_os = "macos")]
const PROC_PGRP_ONLY: u32 = 2;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn proc_listpids(
        kind: u32,
        typeinfo: u32,
        buffer: *mut libc::c_void,
        buffersize: libc::c_int,
    ) -> libc::c_int;
}

/// Queries Darwin's kernel process table directly for members of `process_group_id`.
///
/// Avoids spawning `/bin/ps` (which blocks async workers and relies on `PATH`) and avoids
/// `killpg(pgid, 0)` returning `EPERM` on macOS while exited members await reaping, which
/// previously aborted cleanup verification instead of waiting for the group to drain.
#[cfg(target_os = "macos")]
pub(super) fn process_group_has_live_members(process_group_id: i32) -> Result<bool, io::Error> {
    let pgid = u32::try_from(process_group_id)
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid process group ID"))?;
    let mut pid: libc::pid_t = 0;
    let buffer_size = i32::try_from(std::mem::size_of::<libc::pid_t>())
        .map_err(|_| io::Error::other("pid_t size exceeds c_int"))?;
    // SAFETY: `pid` is a valid writable `pid_t` buffer of `buffer_size` bytes, and
    // `proc_listpids` is provided by `libSystem` on macOS.
    let bytes = unsafe {
        proc_listpids(
            PROC_PGRP_ONLY,
            pgid,
            (&raw mut pid).cast::<libc::c_void>(),
            buffer_size,
        )
    };
    if bytes < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes > 0)
}

#[cfg(all(unix, not(target_os = "linux"), not(target_os = "macos")))]
pub(super) fn process_group_has_live_members(process_group_id: i32) -> Result<bool, io::Error> {
    let output = std::process::Command::new("ps")
        .args(["-o", "state=", "-g", &process_group_id.to_string()])
        .output()?;
    if !output.status.success() {
        return process_group_exists(process_group_id);
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .any(|state| !state.is_empty()))
}

#[cfg(all(test, target_os = "linux"))]
#[path = "platform_unix/tests.rs"]
mod tests;

#[cfg(all(test, target_os = "macos"))]
#[path = "platform_unix/macos_tests.rs"]
mod macos_tests;
