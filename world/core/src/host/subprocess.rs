//! Bounded subprocess runners, streaming pipelines, and detached session launchers.
use std::{
    collections::{BTreeMap, VecDeque},
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

#[cfg(test)]
use super::spawn_check;
use super::{
    process::{configure_new_session, kill_process_group_hard, spawn_scan, wait_child_bytes},
    run_meta::{self, CmdResult},
    spawn,
};

pub(super) fn build_command(command: &[String], cwd: Option<&Path>) -> std::io::Result<Command> {
    #[cfg(test)]
    spawn_check::check(command);
    let Some((prog, args)) = command.split_first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty command",
        ));
    };
    let resolved = if prog == "zeroshot" {
        run_meta::zeroshot_bin()
    } else {
        prog.as_str()
    };
    let mut cmd = Command::new(resolved);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    Ok(cmd)
}

fn spawn_session(command: &[String], cwd: Option<&Path>, piped: bool) -> std::io::Result<Child> {
    let mut cmd = build_command(command, cwd)?;
    cmd.stdin(Stdio::null());
    if piped {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    } else {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    configure_new_session(&mut cmd, true);
    spawn::spawn_child(&mut cmd)
}

pub fn spawn_streaming(command: &[String], cwd: Option<&Path>) -> std::io::Result<Child> {
    spawn_session(command, cwd, true)
}

pub fn spawn_detached(command: &[String], cwd: Option<&Path>) -> std::io::Result<Child> {
    #[cfg(windows)]
    if command.first().is_some_and(|name| name == "cmd.exe") {
        use std::os::windows::process::CommandExt;
        let mut cmd = build_command(command, cwd)?;
        // A GUI parent has no console. Give the user's terminal its own window.
        cmd.creation_flags(0x00000010);
        return spawn::spawn_child(&mut cmd);
    }
    spawn_session(command, cwd, false)
}

pub(crate) fn read_pipeline<T: Send>(
    command: &[String],
    input: &[u8],
    timeout: Duration,
    reduce: impl FnOnce(BufReader<std::process::ChildStdout>) -> Option<T> + Send,
) -> Option<T> {
    let mut cmd = build_command(command, None).ok()?;
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_scan(&mut cmd).ok()?;
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    std::thread::scope(|scope| {
        let write = scope.spawn(move || stdin.write_all(input));
        let read = scope.spawn(move || reduce(BufReader::new(stdout)));
        let (code, _, _, _) = wait_child_bytes(child, timeout, true);
        write.join().ok()?.ok()?;
        (code == 0).then(|| read.join().ok().flatten()).flatten()
    })
}

fn run_configured(
    mut cmd: Command,
    stdin_bytes: Option<&[u8]>,
    timeout_secs: u64,
) -> std::io::Result<(i32, Vec<u8>, Vec<u8>, bool)> {
    cmd.stdin(if stdin_bytes.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = spawn_scan(&mut cmd)?;
    if let Some(input) = stdin_bytes
        && let Some(mut pipe) = child.stdin.take()
    {
        let _ = pipe.write_all(input);
    }
    Ok(wait_child_bytes(
        child,
        Duration::from_secs(timeout_secs),
        true,
    ))
}

pub fn run_subprocess_env(
    command: &[String],
    cwd: Option<&Path>,
    env: Option<&BTreeMap<String, String>>,
    timeout_secs: u64,
    stdin_text: Option<&str>,
) -> CmdResult {
    let Ok(mut cmd) = build_command(command, cwd) else {
        return CmdResult::fail("empty command");
    };
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(vars) = env {
        cmd.env_clear().envs(vars);
    }
    let (code, out, err, timed_out) =
        match run_configured(cmd, stdin_text.map(str::as_bytes), timeout_secs) {
            Ok(done) => done,
            Err(err) => return CmdResult::fail(format!("OSError: {err}")),
        };
    if timed_out {
        return CmdResult::fail(format!("TimeoutExpired: timed out after {timeout_secs}s"));
    }
    CmdResult {
        code,
        out: String::from_utf8_lossy(&out).into_owned(),
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

pub fn run_subprocess_bytes(
    command: &[String],
    stdin_bytes: Option<&[u8]>,
    timeout_secs: u64,
) -> (i32, Vec<u8>) {
    let Ok(mut cmd) = build_command(command, None) else {
        return (127, Vec::new());
    };
    cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    match run_configured(cmd, stdin_bytes, timeout_secs) {
        Ok((code, out, _, false)) => (code, out),
        _ => (127, Vec::new()),
    }
}

fn collect_stream_lines(
    command: &[String],
    timeout: Duration,
    limit: Option<usize>,
) -> Option<Vec<String>> {
    let Ok(mut cmd) = build_command(command, None) else {
        return None;
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = spawn_scan(&mut cmd) else {
        return None;
    };
    let (tx, rx) = mpsc::sync_channel(256);
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    let deadline = Instant::now() + timeout;
    let idle = Duration::from_millis(180);
    let mut lines = VecDeque::new();
    let mut seen = false;
    let mut disconnected = false;
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        let wait = if seen && timeout >= Duration::from_millis(750) {
            remaining.min(idle)
        } else {
            remaining
        };
        match rx.recv_timeout(wait) {
            Ok(line) => {
                seen = true;
                if let Some(cap) = limit {
                    if cap == 0 {
                        continue;
                    }
                    if lines.len() == cap {
                        lines.pop_front();
                    }
                }
                lines.push_back(line);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                disconnected = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
        }
    }
    drop(rx);
    let mut status = child.try_wait().ok().flatten();
    if status.is_none() && disconnected {
        let exit_deadline = Instant::now() + Duration::from_millis(50);
        while status.is_none() && Instant::now() < exit_deadline {
            std::thread::sleep(Duration::from_millis(5));
            status = child.try_wait().ok().flatten();
        }
    }
    match status {
        Some(exit) if !exit.success() => return None,
        Some(_) => {}
        None => kill_process_group_hard(&mut child),
    }
    Some(lines.into_iter().collect())
}

pub fn stream_subprocess_lines(
    command: &[String],
    timeout: Duration,
    _kill_group: bool,
) -> Vec<String> {
    collect_stream_lines(command, timeout, None).unwrap_or_default()
}

pub fn stream_subprocess_tail_lines(
    command: &[String],
    timeout: Duration,
    limit: usize,
) -> Vec<String> {
    collect_stream_lines(command, timeout, Some(limit)).unwrap_or_default()
}

pub fn try_stream_subprocess_tail_lines(
    command: &[String],
    timeout: Duration,
    limit: usize,
) -> Option<Vec<String>> {
    collect_stream_lines(command, timeout, Some(limit))
}
