use super::*;
use openengine_cluster_testkit::assertions::AssertValue;

fn protocol(resume: Option<&str>) -> CodexProtocol {
    CodexProtocol::new(
        resume,
        json!({"model":"opaque-model"}),
        json!({"input":[{"type":"text","text":"hello"}],"outputSchema":{"type":"object"}}),
        None,
    )
}

#[test]
fn requests_correlate_initialize_thread_turn_schema_and_native_interruption() {
    for resume in [None, Some("thread")] {
        let mut protocol = protocol(resume);
        assert_eq!(CodexProtocol::initialize()["id"], 0);
        let requests = protocol.accept(&json!({"id":0,"result":{}})).assert_value();
        assert_eq!(requests[0]["method"], "initialized");
        assert_eq!(
            requests[1]["method"],
            if resume.is_some() {
                "thread/resume"
            } else {
                "thread/start"
            }
        );
        if resume.is_some() {
            assert_eq!(requests[1]["params"]["threadId"], "thread");
        }
        let requests = protocol
            .accept(&json!({"id":1,"result":{"thread":{"id":"thread"}}}))
            .assert_value();
        assert_eq!(requests[0]["method"], "turn/start");
        assert_eq!(
            requests[0]["params"]["outputSchema"],
            json!({"type":"object"})
        );
        assert_eq!(requests[0]["params"]["threadId"], "thread");
        protocol
            .accept(&json!({"id":2,"result":{"turn":{"id":"turn"}}}))
            .assert_value();
        assert!(!protocol.waiting());
        assert_eq!(
            protocol.interrupt().assert_value()["params"],
            json!({"threadId":"thread","turnId":"turn"})
        );
        protocol.accept(&json!({"id":3,"result":{}})).assert_value();
        assert!(protocol.accept(&json!({"id":3,"result":{}})).is_err());
    }
}

#[test]
fn rejects_missing_unknown_duplicate_ambiguous_and_changed_identifiers() {
    for response in [
        json!({"result":{}}),
        json!({"id":1,"result":{}}),
        json!({"id":3,"result":{}}),
        json!({"id":0,"result":{},"error":{"code":1,"message":"bad"}}),
    ] {
        assert!(protocol(None).accept(&response).is_err());
    }
    let mut protocol = protocol(Some("expected"));
    protocol.accept(&json!({"id":0,"result":{}})).assert_value();
    assert!(protocol.accept(&json!({"id":0,"result":{}})).is_err());
    assert!(
        protocol
            .accept(&json!({"id":1,"result":{"thread":{"id":"foreign"}}}))
            .is_err()
    );
}

#[test]
fn rejects_server_requests_noninteractively_and_only_typed_rpc_errors_classify() {
    let mut protocol = protocol(None);
    let response = protocol
        .accept(
            &json!({"id":"approval","method":"item/commandExecution/requestApproval","params":{}}),
        )
        .assert_value();
    assert_eq!(response[0]["id"], "approval");
    assert_eq!(response[0]["error"]["code"], -32601);
    protocol.accept(&json!({"id":0,"error":{"code":-1,"message":"usage limit exceeded unauthorized model not found"}})).assert_value();
    assert!(protocol.decoder.finish().rejection().is_none());
    let mut protocol = super::tests::protocol(None);
    protocol.accept(&json!({"id":0,"error":{"code":-1,"message":"native","data":{"codexErrorInfo":"usageLimitExceeded"}}})).assert_value();
    assert!(matches!(
        protocol.decoder.finish().rejection(),
        Some(crate::native_v2_runner::NodeRunnerError::QuotaExhausted(_))
    ));
}

#[test]
fn declared_api_key_login_precedes_thread_and_uses_only_the_private_channel() {
    let mut protocol = CodexProtocol::new(None, json!({}), json!({}), Some("private-key"));
    let requests = protocol.accept(&json!({"id":0,"result":{}})).assert_value();
    assert_eq!(requests[0]["method"], "initialized");
    assert_eq!(
        requests[1],
        json!({"id":4,"method":"account/login/start","params":{"type":"apiKey","apiKey":"private-key"}})
    );
    let requests = protocol
        .accept(&json!({"id":4,"result":{"type":"apiKey"}}))
        .assert_value();
    assert_eq!(requests[0]["method"], "thread/start");
}

#[test]
fn additional_directories_extend_native_roots_on_start_and_resume_without_replacing_policy() {
    let base = std::env::temp_dir();
    let cwd = base.join("codex-workspace");
    let existing = base.join("codex-existing");
    let added = base.join("codex-added");
    for resume in [None, Some("thread")] {
        let mut protocol = CodexProtocol::new(
            resume,
            json!({}),
            json!({"runtimeWorkspaceRoots":["relative",added,"relative"]}),
            None,
        );
        let requests = protocol.accept(&json!({"id":0,"result":{}})).assert_value();
        assert!(requests[1]["params"].get("runtimeWorkspaceRoots").is_none());
        let requests = protocol.accept(&json!({"id":1,"result":{
            "thread":{"id":"thread"},"cwd":cwd,"runtimeWorkspaceRoots":[cwd,existing],
            "activePermissionProfile":{"id":"native-profile"},"sandbox":{"type":"workspaceWrite"}
        }})).assert_value();
        assert_eq!(
            requests[0]["params"]["runtimeWorkspaceRoots"],
            json!([cwd, existing, cwd.join("relative"), added])
        );
        assert!(requests[0]["params"].get("sandboxPolicy").is_none());
        assert!(requests[0]["params"].get("permissions").is_none());
    }
}

#[test]
fn additional_directories_require_native_resolved_roots_and_working_directory() {
    for fields in [
        json!({}),
        json!({"cwd":"relative","runtimeWorkspaceRoots":[]}),
    ] {
        let mut protocol = CodexProtocol::new(
            None,
            json!({}),
            json!({"runtimeWorkspaceRoots":["extra"]}),
            None,
        );
        protocol.accept(&json!({"id":0,"result":{}})).assert_value();
        let mut result = fields;
        result["thread"] = json!({"id":"thread"});
        assert!(protocol.accept(&json!({"id":1,"result":result})).is_err());
    }
}

#[test]
fn chatgpt_requires_an_acknowledged_ephemeral_login_before_start_or_resume() {
    for resume in [None, Some("thread")] {
        for ack in ["apiKey", "chatgptAuthTokens"] {
            let mut protocol = protocol(resume);
            protocol.use_chatgpt(json!({"accessToken":"access","chatgptAccountId":"one"}));
            let requests = protocol.accept(&json!({"id":0,"result":{}})).assert_value();
            assert_eq!(
                requests[1],
                json!({"id":4,"method":"account/login/start","params":{
                    "type":"chatgptAuthTokens","accessToken":"access","chatgptAccountId":"one"
                }})
            );
            assert!(!protocol.can_refresh());
            let next = protocol.accept(&json!({"id":4,"result":{"type":ack}}));
            if ack == "apiKey" {
                assert!(next.is_err());
            } else {
                assert_eq!(
                    next.assert_value()[0]["method"],
                    if resume.is_some() {
                        "thread/resume"
                    } else {
                        "thread/start"
                    }
                );
                assert!(protocol.can_refresh());
            }
        }
    }
}
