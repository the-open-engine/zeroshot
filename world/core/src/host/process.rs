//! Process-group isolation, priority lowering, and bounded child draining.
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    io::Read,
    process::{Child, Command},
    time::{Duration, Instant},
};

use super::spawn;

/// Background work runs beside the user's own: scans, git reads and probes start at nice 10, so the
/// machine stays responsive however many repositories the map watches. User actions keep normal priority.
#[cfg(unix)]
const BACKGROUND_NICE: libc::c_int = 10;

fn spawn_reader<R: Read + Send + 'static>(
    mut stream: Option<R>,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut reader) = stream {
            let _ = reader.read_to_end(&mut buf);
        }
        buf
    })
}

pub(super) fn wait_child_bytes(
    mut child: Child,
    timeout: Duration,
    kill_group: bool,
) -> (i32, Vec<u8>, Vec<u8>, bool) {
    let out_handle = spawn_reader(child.stdout.take());
    let err_handle = spawn_reader(child.stderr.take());
    let start = Instant::now();
    let mut poll_ms = 1u64;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = out_handle.join().unwrap_or_default();
                let err = err_handle.join().unwrap_or_default();
                return (status.code().unwrap_or(1), out, err, false);
            }
            Ok(None) if start.elapsed() >= timeout => {
                if kill_group {
                    kill_process_group_hard(&mut child);
                } else {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                return (127, Vec::new(), Vec::new(), true);
            }
            Ok(None) => {
                std::thread::sleep(Duration::from_millis(poll_ms));
                poll_ms = (poll_ms * 2).min(10);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return (127, Vec::new(), Vec::new(), false);
            }
        }
    }
}

/// Starts a bounded command in its own process group, so a timeout still kills
/// the whole tree, then lowers that group. Without a `pre_exec` hook std uses
/// posix_spawn: a `fork` copies this process's page tables, and the server polls
/// several commands a second while holding gigabytes.
pub(super) fn spawn_scan(cmd: &mut Command) -> std::io::Result<Child> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    let child = spawn::spawn_child(cmd)?;
    #[cfg(unix)]
    // SAFETY: only raises the nice value of the group this call just created.
    unsafe {
        libc::setpriority(libc::PRIO_PGRP, child.id() as libc::id_t, BACKGROUND_NICE);
    }
    Ok(child)
}

/// Lowers the calling thread for long-running background work: utility QoS on macOS, which prefers
/// efficiency cores, and nice 10 on Linux. Linux threads it spawns inherit this; macOS threads do not.
pub fn lower_thread_priority() {
    #[cfg(target_vendor = "apple")]
    // SAFETY: changes only the calling thread's scheduling class.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: changes only the calling thread's nice value; Linux schedules threads individually.
    unsafe {
        libc::setpriority(
            libc::PRIO_PROCESS,
            libc::gettid() as libc::id_t,
            BACKGROUND_NICE,
        );
    }
}

pub(super) fn configure_new_session(cmd: &mut Command, enabled: bool) {
    #[cfg(unix)]
    if enabled {
        // SAFETY: setsid is async-signal-safe and runs between fork and exec in the child.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = (cmd, enabled);
}

pub fn kill_process_group_hard(child: &mut Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        if pid > 0 {
            // SAFETY: signaling our child's process group created via setsid.
            unsafe {
                libc::killpg(pid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn process_group_alive(child: &Child) -> bool {
    #[cfg(unix)]
    // SAFETY: signal 0 only checks our owned process group, including descendants.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, 0) == 0
    }
    #[cfg(not(unix))]
    {
        let _ = child;
        false
    }
}

pub fn terminate_process_group(child: &mut Child, grace: Duration) {
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        if pid > 0 {
            // SAFETY: gracefully sending SIGTERM to child process group.
            unsafe {
                libc::killpg(pid, libc::SIGTERM);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = child.kill();

    let start = Instant::now();
    while start.elapsed() < grace {
        if child.try_wait().ok().flatten().is_some() && !process_group_alive(child) {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    kill_process_group_hard(child);
}

/// Emergency brakes signal every owned group concurrently within one grace period.
pub fn terminate_process_groups(children: Vec<Child>) {
    std::thread::scope(|scope| {
        for mut child in children {
            scope.spawn(move || terminate_process_group(&mut child, Duration::from_millis(750)));
        }
    });
}
