use std::io;
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};

use super::process_group_has_live_members;

#[test]
fn macos_process_group_probe_detects_live_root_and_absent_groups_without_ps() {
    // SAFETY: `getpgrp` only reads the current process group ID.
    let current = unsafe { libc::getpgrp() };
    assert!(
        process_group_has_live_members(current).expect("current pgrp probe succeeds"),
        "current process must appear in its own process group"
    );
    // PID 1 (`launchd`) is root-owned; kernel inspection must report it live rather than EPERM.
    assert!(
        process_group_has_live_members(1).expect("root-owned pgrp probe must not fail with EPERM"),
        "launchd process group must report live members"
    );
    assert!(
        !process_group_has_live_members(i32::MAX).expect("absent pgrp probe succeeds"),
        "unused process group must report empty"
    );
    for invalid in [0, -1, i32::MIN] {
        let error = process_group_has_live_members(invalid).expect_err("non-positive pgid fails");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}

#[test]
fn macos_process_group_probe_reports_exited_unreaped_member_as_present_not_eperm() {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "exit 0"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: `setpgid(0, 0)` is async-signal-safe and isolates the child in its own pgrp.
    unsafe {
        command.pre_exec(|| {
            if libc::setpgid(0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().expect("child spawns");
    let pid = child.id();
    let pgid = i32::try_from(pid).expect("pid fits i32");

    // Wait for exit without reaping so the group holds only an exited zombie member.
    // On macOS, `killpg(pgid, 0)` returns EPERM here; `proc_listpids` must return Ok(true).
    let mut exited = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    // SAFETY: `exited` is a valid out-pointer for `waitid`.
    while unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            exited.as_mut_ptr(),
            libc::WEXITED | libc::WNOWAIT,
        )
    } != 0
    {
        let error = io::Error::last_os_error();
        assert_eq!(error.raw_os_error(), Some(libc::EINTR), "{error}");
    }

    let present = process_group_has_live_members(pgid)
        .expect("exited unreaped member must not fail with EPERM");
    assert!(present, "unreaped zombie member is still in the group");

    let status = child.wait().expect("child reaps cleanly");
    assert!(status.success());
    assert!(
        !process_group_has_live_members(pgid).expect("reaped group probe succeeds"),
        "reaped process group must report empty"
    );
}
