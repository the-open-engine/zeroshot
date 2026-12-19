use super::*;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use openengine_cluster_testkit::{assertions::AssertValue, fixture::python3_script};
use crate::native_v2_candidate::test_support::TestDirectory;
use crate::native_v2_runner::test_support::control_with_capacity;

fn account(directory: &TestDirectory) -> Arc<DirectChatGpt> {
    let home = directory
        .path()
        .canonicalize()
        .assert_value()
        .join("account");
    ensure_private_directory(&home).assert_value();
    let executable = directory.write_executable(
        "codex",
        &python3_script(
            r#"#!/usr/bin/env python3
import json, os, pathlib, sys
home = pathlib.Path(os.environ["CODEX_HOME"])
assert home == pathlib.Path.cwd()
for line in sys.stdin:
    req = json.loads(line)
    if req["method"] == "initialized":
        continue
    if req["method"] == "getAuthStatus":
        assert req["params"] == {"includeToken": False, "refreshToken": True}
        (home / "rotated").touch(exist_ok=False)
        path = home / "auth.json"
        cache = json.loads(path.read_text())
        cache["tokens"]["access_token"] = "next-access"
        path.write_text(json.dumps(cache))
    print(json.dumps({"id": req["id"], "result": {}}), flush=True)
"#,
        ),
    );
    Arc::new(DirectChatGpt {
        home,
        executable,
        refresh: Arc::default(),
    })
}

fn save(owner: &DirectChatGpt, mode: &str, id: &str) {
    let cache = json!({"auth_mode":mode, "tokens":{
        "access_token":"first-access","refresh_token":"private-refresh","account_id":id
    }});
    let mut file =
        private_file(&owner.home.join("auth.json"), FileAccess::ReadWrite).assert_value();
    file.set_len(0).assert_value();
    write!(&mut file, "{cache}").assert_value();
}

#[test]
fn rejects_missing_wrong_mode_public_or_linked_login_files() {
    let directory = TestDirectory::new("direct-chatgpt-login");
    let owner = account(&directory);
    let path = owner.home.join("auth.json");
    assert!(matches!(
        owner.login(),
        Err(NodeRunnerError::AuthenticationRequired(_))
    ));
    save(&owner, "apikey", "one");
    assert!(owner.login().is_err());
    save(&owner, "chatgpt", "");
    assert!(owner.login().is_err());
    save(&owner, "chatgpt", "one");
    assert_eq!(
        owner.login().assert_value().credentials(),
        json!({
            "accessToken":"first-access","chatgptAccountId":"one","chatgptPlanType":null
        })
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).assert_value();
    assert!(owner.login().is_err());
    save(&owner, "chatgpt", "one");
    let other = directory.child("other");
    fs::rename(&path, &other).assert_value();
    symlink(other, path).assert_value();
    assert!(owner.login().is_err());
}

#[tokio::test]
async fn parallel_workers_share_one_rotation_and_cannot_switch_accounts() {
    let directory = TestDirectory::new("direct-chatgpt-rotation");
    let owner = account(&directory);
    save(&owner, "chatgpt", "one");
    let mut first = owner.login().assert_value();
    let mut second = owner.login().assert_value();
    let (_cancel, control, _events) = control_with_capacity(16);
    let request = json!({"id":"r","params":{"previousAccountId":"one","reason":"unauthorized"}});
    let (a, b) = tokio::join!(
        first.refresh(&request, &control),
        second.refresh(&request, &control)
    );
    for response in [a, b] {
        assert_eq!(
            response.assert_value(),
            json!({"id":"r","result":{
                "accessToken":"next-access","chatgptAccountId":"one","chatgptPlanType":null
            }})
        );
    }
    assert!(owner.home.join("rotated").is_file());
    save(&owner, "chatgpt", "other");
    assert!(first.refresh(&request, &control).await.is_err());
    assert_eq!(second.token(), "next-access");
}

#[tokio::test]
async fn cancelled_or_mismatched_requests_do_not_start_a_refresh() {
    let directory = TestDirectory::new("direct-chatgpt-cancel");
    let owner = account(&directory);
    save(&owner, "chatgpt", "one");
    let mut login = owner.login().assert_value();
    let (cancel, control, _events) = control_with_capacity(16);
    let mut request =
        json!({"id":1,"params":{"previousAccountId":"other","reason":"unauthorized"}});
    assert!(login.refresh(&request, &control).await.is_err());
    request["params"]["previousAccountId"] = json!("one");
    cancel.send_replace(true);
    assert!(login.refresh(&request, &control).await.is_err());
    assert!(!owner.home.join("rotated").exists());
}

#[tokio::test]
async fn refreshed_login_redacts_both_tokens_from_live_output_and_failure_diagnostics() {
    use super::super::{
        CodexSession, ProcessOpen, ProcessSessionCommand, ProcessTurnContext,
        ProviderExecutionFiles, WorkspaceCapability, exchange_turn, open_process,
    };
    use crate::execution::{WorkspaceAccessMode, process::HostedProcessScope};
    use crate::native_v2_runner::{DurableNodeEvent, test_support};

    let directory = TestDirectory::new("chatgpt-refresh-output");
    let owner = account(&directory);
    save(&owner, "chatgpt", "one");
    let login = owner.login().assert_value();
    let mut redactions = vec![login.token().to_owned()];
    let (_cancel, control, mut events) = control_with_capacity(16);
    let files =
        ProviderExecutionFiles::for_test(directory.path(), HostedProcessScope::WriterExecution(1))
            .assert_value();
    let executable = directory.write_executable(
        "app-server",
        &python3_script(include_str!("tests/app_server.py")),
    );
    let command = ProcessSessionCommand {
        program: executable.display().to_string(),
        argv: vec![
            "--config".into(),
            "cli_auth_credentials_store=\"ephemeral\"".into(),
        ],
        environment: [
            ("SCENARIO".into(), "chatgpt-refresh".into()),
            (
                "CAPTURE_PATH".into(),
                directory.child("requests").display().to_string(),
            ),
        ]
        .into(),
        workspace: WorkspaceCapability {
            current_dir: directory.path().to_owned(),
            mode: WorkspaceAccessMode::ReadWrite,
        },
        deadline: None,
    };
    let ProcessOpen::Ready(mut process) = open_process(Arc::new(files), command, &control)
        .await
        .assert_value()
    else {
        panic!("fixture did not start")
    };
    process.login = Some(login);
    let session = Arc::new(CodexSession::new());
    let invocation = test_support::null_worker_invocation(
        test_support::request("refresh", "worker", (1, 1)),
        session.clone(),
    );
    let context = ProcessTurnContext {
        control: &control,
        session: &session,
        resumed: false,
        resume: None,
        invocation: &invocation,
    };
    let output = tokio::time::timeout(
        Duration::from_secs(20),
        exchange_turn(&mut process, "prompt", &context, &mut redactions),
    )
    .await
    .assert_value()
    .assert_value();
    drop(control);
    let mut logs = String::new();
    while let Ok(event) = events.recv().await {
        if let DurableNodeEvent::Output { output, .. } = event {
            logs.push_str(&output.text);
        }
    }
    let Some(NodeRunnerError::AuthenticationRequired(detail)) = output.rejection() else {
        panic!("expected a rejected turn")
    };
    assert_eq!(redactions, ["first-access", "next-access"]);
    assert!(logs.contains("live [REDACTED] [REDACTED]"), "{logs}");
    assert!(detail.contains("failed [REDACTED] [REDACTED]"), "{detail}");
    assert!(
        detail.contains("diagnostic [REDACTED] [REDACTED]"),
        "{detail}"
    );
    for token in redactions {
        assert!(!logs.contains(&token) && !detail.contains(&token));
    }
}
