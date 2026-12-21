//! Supervised Restic access for private workspace checkpoint repositories.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::time::Instant;

use crate::execution::platform::{self, FileAccess};
use crate::execution::process::TailBuffer;
use crate::native_v2_capsule::provider_process::{
    private_shell_values, redaction_values, redact_stderr_boundary, safe_provider_text,
};
use crate::native_v2_runner::bounded_log_text;
use crate::execution::process::platform::{
    ProcessContainment, capture_process_tree, configure_process, register_process_tree_for,
    terminate_process_tree,
};
use super::stopped;

const MAX_RECORD_BYTES: usize = 2 * 1024 * 1024;
const OPERATION_TIMEOUT: Duration = Duration::from_secs(900);
const PASSWORD_BYTES: usize = 32;
const MAX_STDERR_BYTES: usize = 4 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct ResticProgram {
    executable: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    arguments: Vec<String>,
    #[cfg(test)]
    #[serde(default)]
    in_process_test_fake: bool,
    #[cfg(test)]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stored_test_program: bool,
}

impl ResticProgram {
    pub(super) fn for_restore(self) -> io::Result<Self> {
        #[cfg(test)]
        if self.in_process_test_fake || self.stored_test_program {
            return Ok(self);
        }
        Self::discover().or_else(|error| {
            if self.executable.is_file() {
                Ok(self)
            } else {
                Err(io::Error::new(
                    error.kind(),
                    format!(
                        "restic was not found through ZEROSHOT_RESTIC, beside zeroshot, or on PATH; \
                         stored executable {:?} is unavailable: {error}",
                        self.executable,
                    ),
                ))
            }
        })
    }

    pub(super) fn discover() -> io::Result<Self> {
        if let Some(configured) = std::env::var_os("ZEROSHOT_RESTIC") {
            return Self::from_path(PathBuf::from(configured)).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("ZEROSHOT_RESTIC does not name a restic executable: {error}"),
                )
            });
        }
        let name = if cfg!(windows) {
            "restic.exe"
        } else {
            "restic"
        };
        if let Some(parent) = std::env::current_exe()?.parent() {
            let sibling = parent.join(name);
            if sibling.is_file() {
                return Self::from_path(sibling);
            }
        }
        if let Some(search) = std::env::var_os("PATH") {
            for directory in std::env::split_paths(&search) {
                let candidate = directory.join(name);
                if candidate.is_file() {
                    return Self::from_path(candidate);
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the bundled restic executable is unavailable; place restic beside zeroshot, on PATH, \
             or name it with ZEROSHOT_RESTIC",
        ))
    }

    fn from_path(path: PathBuf) -> io::Result<Self> {
        let executable = std::fs::canonicalize(path)?;
        let metadata = std::fs::metadata(&executable)?;
        if !metadata.is_file() {
            return Err(io::Error::other("restic executable is not a file"));
        }
        Ok(Self {
            executable,
            arguments: Vec::new(),
            #[cfg(test)]
            in_process_test_fake: false,
            #[cfg(test)]
            stored_test_program: false,
        })
    }

    #[cfg(test)]
    pub(crate) fn test(executable: PathBuf, arguments: Vec<String>) -> io::Result<Self> {
        let mut program = Self::from_path(executable)?;
        program.arguments = arguments;
        program.stored_test_program = true;
        Ok(program)
    }

    #[cfg(test)]
    pub(crate) fn fake(_directory: &Path) -> io::Result<Self> {
        Ok(Self {
            executable: PathBuf::from("in-process-test-restic"),
            arguments: Vec::new(),
            in_process_test_fake: true,
            stored_test_program: false,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SnapshotId(String);

impl SnapshotId {
    pub(super) fn parse(value: String) -> io::Result<Self> {
        if value.len() != 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(io::Error::other(
                "restic returned an invalid snapshot identity",
            ));
        }
        Ok(Self(value))
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

pub(super) struct Repository {
    program: ResticProgram,
    root: PathBuf,
    redactions: Vec<String>,
    deadline: Option<Instant>,
    stopping: Option<tokio::sync::watch::Receiver<bool>>,
}

impl Repository {
    pub(super) fn new(program: ResticProgram, root: PathBuf) -> Self {
        Self {
            program,
            root,
            redactions: Vec::new(),
            deadline: None,
            stopping: None,
        }
    }

    pub(super) fn with_redactions(mut self, redactions: Vec<String>) -> Self {
        self.redactions = redactions;
        self
    }

    /// Stops every later operation at `deadline`, which replaces the per-operation limit: a
    /// configured preparation deadline may allow a restore longer than that limit.
    pub(super) fn with_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }

    pub(super) fn with_stop_request(
        mut self,
        stopping: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Self {
        self.stopping = stopping;
        self
    }

    pub(super) async fn initialize(&self) -> io::Result<()> {
        self.prepare_paths()?;
        if let Err(error) = self.run(&self.root, &arguments(["cat", "config"])).await {
            // A stopped probe must retain its cleanup evidence. Trying another command could
            // replace unconfirmed cleanup with a clean pre-start cancellation marker.
            if self
                .stopping
                .as_ref()
                .is_some_and(|request| *request.borrow())
            {
                return Err(error);
            }
            self.run(&self.root, &arguments(["init"])).await?;
        }
        self.run(&self.root, &arguments(["unlock", "--remove-all"]))
            .await?;
        Ok(())
    }

    pub(super) async fn backup(
        &self,
        source: &Path,
        parent: Option<&SnapshotId>,
    ) -> io::Result<SnapshotId> {
        let mut arguments = arguments([
            "backup",
            ".",
            "--json",
            "--host",
            "zeroshot",
            "--pack-size",
            "16",
        ]);
        if let Some(parent) = parent {
            arguments.push("--parent".into());
            arguments.push(parent.as_str().into());
        }
        let output = self.run(source, &arguments).await?;
        backup_snapshot(&output)
    }

    pub(super) async fn restore(&self, snapshot: &SnapshotId, target: &Path) -> io::Result<()> {
        let arguments = [
            OsString::from("restore"),
            snapshot.as_str().into(),
            "--target".into(),
            target.as_os_str().to_owned(),
        ];
        self.run(&self.root, &arguments).await?;
        Ok(())
    }

    pub(super) async fn restore_conversations(
        &self,
        snapshot: &SnapshotId,
        target: &Path,
    ) -> io::Result<()> {
        let arguments = [
            OsString::from("restore"),
            snapshot.as_str().into(),
            "--target".into(),
            target.as_os_str().to_owned(),
            "--include".into(),
            "/conversations".into(),
        ];
        self.run(&self.root, &arguments).await?;
        Ok(())
    }

    fn prepare_paths(&self) -> io::Result<()> {
        platform::private_directory(&self.root)?;
        platform::private_directory(&self.repository_path())?;
        self.ensure_password()
    }

    fn ensure_password(&self) -> io::Result<()> {
        let password = self.password_path();
        match platform::private_file(&password, FileAccess::Read) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let mut random = [0_u8; PASSWORD_BYTES];
                getrandom::fill(&mut random).map_err(io::Error::other)?;
                let encoded = random
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                let mut file = platform::private_file(&password, FileAccess::CreateNew)?;
                file.write_all(encoded.as_bytes())?;
                file.write_all(b"\n")?;
                file.sync_all()
            }
            Err(error) => Err(error),
        }
    }

    fn repository_path(&self) -> PathBuf {
        self.root.join("repository")
    }

    fn password_path(&self) -> PathBuf {
        self.root.join("password")
    }

    async fn run(&self, directory: &Path, arguments: &[OsString]) -> io::Result<Vec<u8>> {
        if self
            .stopping
            .as_ref()
            .is_some_and(|request| *request.borrow())
        {
            return Err(stopped());
        }
        #[cfg(test)]
        if self.program.in_process_test_fake {
            return self.run_test_fake(directory, arguments);
        }
        self.run_with_timeout(directory, arguments, self.operation_timeout())
            .await
    }

    fn operation_timeout(&self) -> Duration {
        self.deadline.map_or(OPERATION_TIMEOUT, |deadline| {
            deadline.saturating_duration_since(Instant::now())
        })
    }

    async fn run_with_timeout(
        &self,
        directory: &Path,
        arguments: &[OsString],
        timeout: Duration,
    ) -> io::Result<Vec<u8>> {
        let operation = operation_name(arguments);
        let stopping = self.stopping.clone();
        if stopping.as_ref().is_some_and(|request| *request.borrow()) {
            return Err(stopped());
        }
        let mut environment = BTreeMap::new();
        platform::process_environment(&mut environment);
        let mut command = Command::new(&self.program.executable);
        command
            .args(&self.program.arguments)
            .arg("--no-cache")
            .args(arguments)
            .current_dir(directory)
            .env_clear()
            .envs(environment)
            .env("HOME", &self.root)
            // Pack creation needs writable scratch space even when the controller's ambient
            // temporary directory is unavailable. Keep it in the existing private repository.
            .env("TMPDIR", &self.root)
            .env("TMP", &self.root)
            .env("TEMP", &self.root)
            .env("RESTIC_PASSWORD_FILE", self.password_path())
            .env("RESTIC_REPOSITORY", self.repository_path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // A configured Restic may be a wrapper with its own children. Contain the whole tree so
        // every operation ends with it confirmed stopped before its caller releases ownership.
        let registration = register_process_tree_for(ProcessContainment::ProcessGroup)
            .map_err(|error| operation_io_error(operation, "start", error))?;
        configure_process(&mut command, ProcessContainment::ProcessGroup);
        let mut child = command
            .spawn()
            .map_err(|error| operation_io_error(operation, "start", error))?;
        let tree = capture_process_tree(registration, &mut child)
            .map_err(|error| operation_io_error(operation, "start", error))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("restic stdout is unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("restic stderr is unavailable"))?;
        // Keep the tail outside the timed/cancellable future: a timeout must not discard output
        // already drained. The same bounded buffer is used by native provider processes.
        let mut stderr_tail = TailBuffer::new(MAX_STDERR_BYTES);
        let completion = tokio::time::timeout(timeout, async {
            tokio::try_join!(
                async {
                    operation_output(stdout, operation == "backup")
                        .await
                        .map_err(|error| operation_io_error(operation, "stdout read", error))
                },
                async {
                    retain_stderr(stderr, &mut stderr_tail)
                        .await
                        .map_err(|error| operation_io_error(operation, "stderr read", error))
                },
                async {
                    child
                        .wait()
                        .await
                        .map_err(|error| operation_io_error(operation, "wait", error))
                },
            )
        });
        let result = tokio::select! {
            result = completion => result,
            () = crate::execution::process::wait_for_stop_request(stopping) => Ok(Err(stopped())),
        };
        // Main-process exit is not tree exit: a helper that closed its output may still run.
        let termination = terminate_process_tree(&tree, &mut child).await;
        let outcome = match result {
            Ok(Ok((output, (), status))) if status.success() => Ok(output),
            Ok(Ok((_, (), status))) => Err(io::Error::other(format!(
                "restic {operation} failed ({status})"
            ))),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("restic {operation} timed out"),
            )),
        };
        let outcome = if termination.cleanup.proves_tree_empty() && termination.error.is_none() {
            outcome
        } else {
            let error = outcome
                .err()
                .unwrap_or_else(|| io::Error::other(format!("restic {operation} succeeded")));
            Err(io::Error::new(
                error.kind(),
                format!("{error}; its process cleanup is unconfirmed"),
            ))
        };
        let error = match outcome {
            Ok(output) => return Ok(output),
            Err(error) => error,
        };
        // Preserve the typed confirmed-stop marker used by the supervisor.
        if error
            .get_ref()
            .is_some_and(|cause| cause.is::<super::CheckpointStopped>())
        {
            return Err(error);
        }
        let report = self.save_failure(&stderr_tail).await;
        Err(match report {
            Some(path) => io::Error::new(
                error.kind(),
                format!(
                    "{error}; private diagnostic: {} in checkpoint repository",
                    path.display()
                ),
            ),
            None => error,
        })
    }

    async fn save_failure(&self, tail: &TailBuffer) -> Option<PathBuf> {
        let tail = tail.snapshot();
        if tail.bytes.is_empty() {
            return None;
        }
        let environment = std::env::vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        // Restic receives its repository credential through a private file, not the environment.
        let mut password = String::new();
        if let Ok(file) = platform::private_file(&self.password_path(), FileAccess::Read) {
            let _ = file
                .take((PASSWORD_BYTES * 2 + 1) as u64)
                .read_to_string(&mut password);
        }
        let redactions = redaction_values(
            self.redactions
                .iter()
                .map(String::as_str)
                .chain(private_shell_values(&environment))
                .chain(std::iter::once(password.trim())),
        );
        let prefix = if tail.truncated {
            "stderr (truncated tail): "
        } else {
            "stderr: "
        };
        // Remove a credential cut by the tail boundary before another (possibly one-character)
        // secret can replace bytes inside it and prevent the existing suffix matcher finding it.
        let text = redact_stderr_boundary(
            format!("{prefix}{}", String::from_utf8_lossy(&tail.bytes)),
            &redactions.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let report = bounded_log_text(safe_provider_text(&text, &redactions), MAX_STDERR_BYTES);
        let directory = self.root.join("diagnostics");
        platform::private_directory(&self.root).ok()?;
        platform::private_directory(&directory).ok()?;
        let relative =
            PathBuf::from("diagnostics").join(format!("restic-{}.txt", uuid::Uuid::now_v7()));
        let path = self.root.join(&relative);
        let file = platform::private_file(&path, FileAccess::CreateNew).ok()?;
        let temporary = tempfile::TempPath::try_from_path(path).ok()?;
        let temporary = tempfile::NamedTempFile::from_parts(file, temporary);
        let mut writer = temporary.as_file().try_clone().ok()?;
        // Freeze redactions and open the private report while this future still owns storage.
        // On cancellation its guard unlinks the file; detached writes use only the open handle
        // and cannot reread deleted credentials or recreate a discarded repository.
        let writing = tokio::task::spawn_blocking(move || {
            writer.write_all(report.as_bytes())?;
            writer.sync_all()
        });
        tokio::select! {
            result = writing => result.ok()?.ok()?,
            // Reporting is optional: a late stop keeps the original operation/cleanup error.
            () = crate::execution::process::wait_for_stop_request(self.stopping.clone()) => return None,
        }
        temporary.keep().ok()?;
        Some(relative)
    }

    #[cfg(test)]
    fn run_test_fake(&self, directory: &Path, arguments: &[OsString]) -> io::Result<Vec<u8>> {
        let command = arguments
            .first()
            .and_then(|value| value.to_str())
            .ok_or_else(|| io::Error::other("fake restic command is invalid"))?;
        match command {
            "cat" => std::fs::read(self.repository_path().join("config")),
            "init" => self.initialize_test_fake(),
            "unlock" => Ok(Vec::new()),
            "backup" => self.backup_test_fake(directory),
            "restore" => self.restore_test_fake(arguments),
            _ => Err(io::Error::other("fake restic command is unsupported")),
        }
    }

    #[cfg(test)]
    fn initialize_test_fake(&self) -> io::Result<Vec<u8>> {
        platform::private_directory(&self.repository_path())?;
        std::fs::write(self.repository_path().join("config"), b"fake-restic-v1\n")?;
        Ok(Vec::new())
    }

    #[cfg(test)]
    fn backup_test_fake(&self, source: &Path) -> io::Result<Vec<u8>> {
        if self.root.join("fail-backup").exists() {
            return Err(io::Error::other("fake restic backup failed"));
        }
        let mut random = [0_u8; 32];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let snapshot = random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let snapshots = self.repository_path().join("snapshots");
        platform::private_directory(&snapshots)?;
        // Windows canonicalization gives descendants an extended-length path. A staged tree and
        // its copy below a local run's repository can otherwise exceed MAX_PATH.
        let source = source.canonicalize()?;
        let snapshots = snapshots.canonicalize()?;
        crate::native_v2_capsule::provider_process::copy_workspace_entry(
            &source,
            &snapshots.join(&snapshot),
        )?;
        let mut output = serde_json::to_vec(&serde_json::json!({
            "message_type": "summary",
            "snapshot_id": snapshot,
        }))
        .map_err(io::Error::other)?;
        output.push(b'\n');
        Ok(output)
    }

    #[cfg(test)]
    fn restore_test_fake(&self, arguments: &[OsString]) -> io::Result<Vec<u8>> {
        if self.root.join("fail-restore").exists() {
            return Err(io::Error::other("fake restic restore failed"));
        }
        let snapshot = arguments
            .get(1)
            .and_then(|value| value.to_str())
            .ok_or_else(|| io::Error::other("fake restic snapshot is invalid"))?;
        let target_index = arguments
            .iter()
            .position(|value| value == "--target")
            .ok_or_else(|| io::Error::other("fake restic target is missing"))?;
        let target = arguments
            .get(target_index + 1)
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other("fake restic target is missing"))?;
        // Read the tree back through the same extended-length path that stored it.
        let snapshots = self.repository_path().join("snapshots").canonicalize()?;
        copy_test_children(&snapshots.join(snapshot), &target)?;
        Ok(Vec::new())
    }
}

fn backup_snapshot(output: &[u8]) -> io::Result<SnapshotId> {
    let mut snapshot = None;
    for line in output
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let value: serde_json::Value = serde_json::from_slice(line)
            .map_err(|_| io::Error::other("restic returned invalid JSON"))?;
        if value["message_type"] == "summary" {
            snapshot = value["snapshot_id"].as_str().map(str::to_owned);
        }
    }
    SnapshotId::parse(snapshot.ok_or_else(|| io::Error::other("restic did not commit a snapshot"))?)
}

#[cfg(test)]
fn copy_test_children(source: &Path, target: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        crate::native_v2_capsule::provider_process::copy_workspace_entry(
            &entry.path(),
            &target.join(entry.file_name()),
        )?;
    }
    Ok(())
}

fn arguments<const N: usize>(values: [&str; N]) -> Vec<OsString> {
    values.into_iter().map(OsString::from).collect()
}

fn operation_name(arguments: &[OsString]) -> &'static str {
    match arguments.first().and_then(|value| value.to_str()) {
        Some("cat") => "cat",
        Some("init") => "init",
        Some("unlock") => "unlock",
        Some("backup") => "backup",
        Some("restore") => "restore",
        _ => "operation",
    }
}

fn operation_io_error(operation: &str, stage: &str, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("restic {operation} {stage} failed ({:?})", error.kind()),
    )
}

async fn discard_output(mut reader: impl AsyncRead + Unpin) -> io::Result<()> {
    tokio::io::copy(&mut reader, &mut tokio::io::sink())
        .await
        .map(|_| ())
}

async fn retain_stderr(
    mut reader: impl AsyncRead + Unpin,
    tail: &mut TailBuffer,
) -> io::Result<()> {
    let mut buffer = [0; MAX_STDERR_BYTES];
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            return Ok(());
        }
        tail.append(&buffer[..read]);
    }
}

async fn operation_output(reader: impl AsyncRead + Unpin, backup: bool) -> io::Result<Vec<u8>> {
    if !backup {
        discard_output(reader).await?;
        return Ok(Vec::new());
    }
    let mut reader = BufReader::new(reader);
    let mut record = Vec::new();
    let mut summary = Vec::new();
    let mut oversized = false;
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            if !oversized {
                retain_summary(&record, &mut summary);
            }
            return Ok(summary);
        }
        let newline = chunk.iter().position(|byte| *byte == b'\n');
        let length = newline.unwrap_or(chunk.len());
        append_record(&mut record, &chunk[..length], &mut oversized);
        reader.consume(length + usize::from(newline.is_some()));
        if newline.is_some() {
            if !oversized {
                retain_summary(&record, &mut summary);
            }
            record.clear();
            oversized = false;
        }
    }
}

fn append_record(record: &mut Vec<u8>, fragment: &[u8], oversized: &mut bool) {
    if *oversized {
        return;
    }
    if record.len() + fragment.len() > MAX_RECORD_BYTES {
        record.clear();
        *oversized = true;
    } else {
        record.extend_from_slice(fragment);
    }
}

fn retain_summary(record: &[u8], summary: &mut Vec<u8>) {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(record) else {
        return;
    };
    if value["message_type"] == "summary" {
        summary.clear();
        summary.extend_from_slice(record);
    }
}

#[cfg(test)]
#[path = "restic/tests.rs"]
mod tests;
