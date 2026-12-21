//! Standalone profile CLI/UI interoperability through the shipped executable.
use super::{Fixture, success};
use std::path::{Path, PathBuf};

#[test]
fn standalone_profiles_share_ui_storage_scopes_defaults_and_native_submission() {
    let fixture = Fixture::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let python = root.join(if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    });
    let python = if python.is_file() {
        python
    } else {
        PathBuf::from(if cfg!(windows) { "python" } else { "python3" })
    };
    let environment = fixture.command(&[]);
    let output = std::process::Command::new(python)
        .env_clear()
        .envs(
            environment
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
        )
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env(
            "ZEROSHOT_RESTIC",
            Path::new(env!("CARGO_BIN_EXE_zeroshot")).with_file_name(if cfg!(windows) {
                "restic.exe"
            } else {
                "restic"
            }),
        )
        .env(
            "ZEROSHOT_PYTHON_NATIVE_BINARY",
            env!("CARGO_BIN_EXE_zeroshot"),
        )
        .current_dir(&fixture.workspace)
        .args(["-c", include_str!("standalone_profiles.py")])
        .arg(fixture.root.path(""))
        .arg(root)
        .output()
        .unwrap();
    success(&output);
}
