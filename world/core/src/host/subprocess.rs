//! Bounded subprocess runners, streaming pipelines, and detached session launchers.
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

#[cfg(test)]
use super::spawn_check;
use super::{
    process::{configure_new_session, spawn_scan, wait_child_bytes},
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

pub fn stream_subprocess_lines(
    command: &[String],
    timeout: Duration,
    kill_group: bool,
) -> Vec<String> {
    stream_subprocess_result(command, timeout, kill_group)
        .out
        .lines()
        .map(str::to_owned)
        .collect()
}

pub(super) fn stream_subprocess_result(
    command: &[String],
    timeout: Duration,
    _kill_group: bool,
) -> CmdResult {
    let Ok(mut cmd) = build_command(command, None) else {
        return CmdResult::fail("empty command");
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match spawn_scan(&mut cmd) {
        Ok(child) => child,
        Err(error) => return CmdResult::fail(format!("OSError: {error}")),
    };
    let (tx, rx) = mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send((false, line)).is_err() {
                    break;
                }
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if tx.send((true, line)).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let deadline = Instant::now() + timeout;
    let idle = Duration::from_millis(180);
    let mut lines = Vec::new();
    let mut errors = Vec::new();
    let mut closed = false;
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        let wait = if !lines.is_empty() && timeout >= Duration::from_millis(750) {
            remaining.min(idle)
        } else {
            remaining
        };
        match rx.recv_timeout(wait) {
            Ok((true, line)) => errors.push(line),
            Ok((false, line)) => lines.push(line),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                closed = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
        }
    }
    // Pipe EOF can arrive just before the OS publishes the child's exit status.
    let remaining = if closed {
        deadline.saturating_duration_since(Instant::now())
    } else {
        Duration::ZERO
    };
    let (code, _, _, timed_out) = wait_child_bytes(child, remaining, true);
    // A live subscription is deliberately stopped at the poll boundary.
    let code = if timed_out { 0 } else { code };
    for (stderr, line) in rx.try_iter() {
        if stderr {
            errors.push(line);
        } else {
            lines.push(line);
        }
    }
    CmdResult {
        code,
        out: lines.join("\n"),
        err: errors.join("\n"),
    }
}
