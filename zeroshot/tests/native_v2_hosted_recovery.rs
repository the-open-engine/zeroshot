//! Real CLI processes and the Python bridge against frozen v1 and run-wide v2 fixtures.
#[tokio::test]
async fn hosted_recovery_cli_and_sdk_process_contract() {
    run_fixture("hosted_recovery_fixture.py").await;
}

#[tokio::test]
async fn hosted_pagination_cli_and_sdk_process_contract() {
    run_fixture("hosted_pagination_fixture.py").await;
}

async fn run_fixture(name: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let venv = root.join(if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    });
    let python = if venv.is_file() {
        venv.into_os_string()
    } else {
        {
            #[cfg(unix)]
            {
                openengine_cluster_testkit::fixture::python3_interpreter().into_os_string()
            }
            #[cfg(windows)]
            {
                std::ffi::OsString::from("python")
            }
        }
    };
    let mut command = tokio::process::Command::new(python);
    command
        .kill_on_drop(true)
        .arg(root.join("zeroshot/tests").join(name))
        .env("PYTHONPATH", root.join("sdks/python/src"))
        .env(
            "ZEROSHOT_PYTHON_NATIVE_BINARY",
            env!("CARGO_BIN_EXE_zeroshot"),
        );
    let output = tokio::time::timeout(std::time::Duration::from_secs(60), command.output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
