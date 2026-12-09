use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use super::NativeV2CliError;

pub const VERSION: &str = concat!("zeroshot ", env!("CARGO_PKG_VERSION"), "\n");

pub(super) fn nonempty_environment(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

pub(super) fn absolute_user_path(
    path: impl Into<PathBuf>,
    invalid_message: &'static str,
) -> Result<PathBuf, NativeV2CliError> {
    let path = path.into();
    if path.is_absolute() && !path.as_os_str().is_empty() {
        Ok(path)
    } else {
        Err(NativeV2CliError::Local(invalid_message.to_owned()))
    }
}

pub(super) fn cleanup_temporary<T>(
    result: Result<T, NativeV2CliError>,
    path: &std::path::Path,
) -> Result<T, NativeV2CliError> {
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

/// Removes the `{store}.<uuid>.tmp` files that saves killed before their commit left in `root`.
/// Saves create, commit or remove their temporary only under the store's exclusive lock, so a
/// caller holding that lock finds only abandoned copies, which may hold deleted or replaced values.
pub(super) fn remove_abandoned_temporaries(
    root: &Path,
    store: &str,
) -> Result<(), NativeV2CliError> {
    for entry in std::fs::read_dir(root).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name();
        let abandoned = name
            .to_str()
            .and_then(|name| {
                name.strip_prefix(store)?
                    .strip_prefix('.')?
                    .strip_suffix(".tmp")
            })
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id));
        if abandoned {
            match std::fs::remove_file(entry.path()) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(io(error));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

pub(super) struct CommitPaths<'a> {
    pub(super) temporary: &'a Path,
    pub(super) destination: &'a Path,
    pub(super) parent: &'a Path,
}

pub(super) fn write_and_commit(
    file: File,
    contents: &[u8],
    paths: CommitPaths<'_>,
) -> Result<(), NativeV2CliError> {
    let mut writer = BufWriter::new(file);
    writer.write_all(contents).map_err(io)?;
    writer.flush().map_err(io)?;
    writer.get_ref().sync_all().map_err(io)?;
    drop(writer);
    crate::execution::platform::commit_file(paths.temporary, paths.destination, paths.parent)
        .map_err(io)
}

pub(crate) fn default_local_state_root() -> Result<PathBuf, NativeV2CliError> {
    if let Some(path) = nonempty_environment("ZEROSHOT_STATE_DIR") {
        return absolute_user_path(path, "controller state path must be absolute");
    }
    #[cfg(windows)]
    {
        let root = nonempty_environment("LOCALAPPDATA")
            .ok_or_else(|| NativeV2CliError::Local("LOCALAPPDATA is unavailable".into()))?;
        absolute_user_path(
            PathBuf::from(root).join("zeroshot").join("state"),
            "controller state path must be absolute",
        )
    }
    #[cfg(unix)]
    default_unix_state_root()
}

#[cfg(unix)]
fn default_unix_state_root() -> Result<PathBuf, NativeV2CliError> {
    if let Some(path) = nonempty_environment("XDG_STATE_HOME") {
        return absolute_user_path(
            PathBuf::from(path).join("zeroshot"),
            "controller state path must be absolute",
        );
    }
    let home = nonempty_environment("HOME")
        .ok_or_else(|| NativeV2CliError::Local("HOME and XDG_STATE_HOME are unavailable".into()))?;
    absolute_user_path(
        PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("zeroshot"),
        "controller state path must be absolute",
    )
}

#[cfg(test)]
#[path = "support/tests.rs"]
mod tests;

pub(super) fn invalid(message: &str) -> NativeV2CliError {
    NativeV2CliError::Usage(message.to_owned())
}
pub(super) fn io(error: std::io::Error) -> NativeV2CliError {
    NativeV2CliError::Local(error.to_string())
}
