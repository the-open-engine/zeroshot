//! The one place a prepared `Command` becomes a child process.
use std::process::{Child, Command};
#[cfg(unix)]
use std::time::Duration;

/// Spawn attempts on ETXTBSY: sleeps of 1, 2, 4, 8 and 16 ms, about 31 ms in all.
#[cfg(unix)]
const TEXT_BUSY_ATTEMPTS: u32 = 6;

/// Every spawn goes through here. An executable written by this process (a stub, or an adapter
/// npm/npx just installed) has had its write descriptor closed, but a child that another thread
/// forked meanwhile holds a copy until its own exec, because O_CLOEXEC only closes it there. Exec
/// of that file inside the window fails with ETXTBSY ("Text file busy"), so retry briefly.
pub(super) fn spawn_child(cmd: &mut Command) -> std::io::Result<Child> {
    #[cfg(unix)]
    {
        let mut backoff = Duration::from_millis(1);
        for _ in 1..TEXT_BUSY_ATTEMPTS {
            match cmd.spawn() {
                Err(err) if err.raw_os_error() == Some(libc::ETXTBSY) => {
                    std::thread::sleep(backoff);
                    backoff *= 2;
                }
                spawned => return spawned,
            }
        }
    }
    cmd.spawn()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{io::Write, os::unix::fs::PermissionsExt};

    // Fails if spawns stop retrying ETXTBSY, so an executable that just finished being written
    // (a test stub, an adapter npx just installed) fails with "Text file busy". It also fails if
    // the retries stop being bounded.
    #[test]
    fn spawn_retries_text_file_busy_within_a_bounded_budget() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("stub");
        let mut writer = std::fs::File::create(&script).unwrap();
        writer.write_all(b"#!/bin/sh\nexit 7\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let held = spawn_child(&mut Command::new(&script)).unwrap_err();
        assert_eq!(held.raw_os_error(), Some(libc::ETXTBSY));

        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            drop(writer);
        });
        let mut child = spawn_child(&mut Command::new(&script)).unwrap();
        release.join().unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(7));
    }
}
