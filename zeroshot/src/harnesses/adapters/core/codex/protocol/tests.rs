use super::*;
use crate::native_v2_runner::test_support;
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
        json!({"id":6,"result":{}}),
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
fn naming_only_accepts_its_own_reply_and_cannot_acknowledge_the_turn() {
    for resume in [None, Some("thread")] {
        let mut protocol = protocol(resume);
        protocol.accept(&json!({"id":0,"result":{}})).assert_value();
        let requests = protocol
            .accept(&json!({"id":1,"result":{"thread":{"id":"thread"}}}))
            .assert_value();
        let invocation = test_support::null_worker_invocation(
            test_support::request("run", "worker", (1, 1)),
            std::sync::Arc::new(super::super::CodexSession::new()),
        );
        let name = protocol.name_new_thread(&requests[0], &invocation, &[]);
        assert_eq!(name.is_some(), resume.is_none());
        let reply = json!({"id":6,"error":{"code":-32601,"message":"unsupported"}});
        if resume.is_none() {
            assert!(protocol.accept(&reply).assert_value().is_empty());
            assert!(protocol.waiting());
            assert!(!protocol.decoder.is_settled());
        }
        assert!(protocol.accept(&reply).is_err());
    }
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

fn quota_protocol(limits: Limits, provider: &str) -> (CodexProtocol, Vec<Value>) {
    let mut protocol = protocol(Some("thread"));
    protocol.limits = limits;
    protocol.accept(&json!({"id":0,"result":{}})).assert_value();
    let requests = protocol
        .accept(&json!({"id":1,"result":{"thread":{"id":"thread"},"modelProvider":provider}}))
        .assert_value();
    (protocol, requests)
}

#[test]
fn quota_lookup_requires_native_provider_and_correlated_failure() {
    for provider in ["openai", "custom"] {
        let (mut protocol, requests) = quota_protocol(Limits::Inspect, provider);
        assert_eq!(requests[0]["method"], "turn/start");
        protocol
            .accept(&json!({"id":2,"result":{"turn":{"id":"turn"}}}))
            .assert_value();
        assert!(protocol.inspect_quota().is_none());
        protocol.decoder.accept(&json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","status":"failed","error":{"codexErrorInfo":"usageLimitExceeded","message":"limit"}}}})).assert_value();
        if provider == "custom" {
            assert!(protocol.inspect_quota().is_none());
            continue;
        }
        let read = protocol.inspect_quota().assert_value();
        assert_eq!(read["method"], "account/rateLimits/read");
        assert_eq!(read["params"]["threadId"], "thread");
        assert!(protocol.inspect_quota().is_none());
        let response = json!({"id":5,"result":{"accountId":"original","ordinaryUsageAllowed":false,
            "rateLimitsByLimitId":{"codex":{"limitId":"codex","primary":{"usedPercent":100,"resetsAt":1000},
                "secondary":{"usedPercent":100,"resetsAt":2000}}}}});
        assert!(protocol.accept(&response).assert_value().is_empty());
        assert!(protocol.inspect_quota().is_none());
        let reset = protocol.decoder.finish().reset.assert_value();
        assert_eq!(reset.account, "original");
        assert_eq!(reset.at, 2000);
    }
}

#[test]
fn quota_rejection_before_turn_acceptance_retains_the_original_prompt() {
    let (mut protocol, _) = quota_protocol(Limits::Inspect, "openai");
    protocol
        .accept(&json!({"id":2,"error":{"code":-1,"message":"native",
        "data":{"codexErrorInfo":"usageLimitExceeded"}}}))
        .assert_value();
    assert_eq!(
        protocol.inspect_quota().assert_value()["params"]["threadId"],
        "thread"
    );
    protocol
        .accept(
            &json!({"id":5,"result":{"accountId":"original","ordinaryUsageAllowed":false,
        "rateLimits":{"limitId":"codex","primary":{"usedPercent":100,"resetsAt":1234}}}}),
        )
        .assert_value();
    let output = protocol.decoder.finish();
    assert!(!output.accepted());
    assert_eq!(output.reset.assert_value().at, 1234);
}

#[test]
fn ambiguous_or_spend_limited_snapshots_never_schedule_recovery() {
    use super::super::failure::Reset;
    let result = json!({"accountId":"original","ordinaryUsageAllowed":false,"rateLimits":{
        "limitId":"codex","primary":{"usedPercent":100,"resetsAt":2000}}});
    assert!(Reset::blocked(&result).is_some());
    for (path, value) in [
        ("/accountId", Value::Null),
        ("/ordinaryUsageAllowed", Value::Null),
        ("/ordinaryUsageAllowed", json!(true)),
        ("/rateLimits/limitId", json!("other")),
        ("/rateLimits/primary/usedPercent", json!(99)),
        ("/rateLimits/primary/resetsAt", json!("5 PM")),
    ] {
        let mut result = result.clone();
        *result.pointer_mut(path).assert_value() = value;
        assert!(Reset::blocked(&result).is_none());
    }
    for (field, value) in [
        ("secondary", json!({"usedPercent":100})),
        ("spendControlReached", json!(true)),
        (
            "rateLimitReachedType",
            json!("workspace_member_credits_depleted"),
        ),
    ] {
        let mut result = result.clone();
        result["rateLimits"][field] = value;
        assert!(Reset::blocked(&result).is_none());
    }
}

#[test]
fn resumption_requires_verified_ordinary_usage_on_same_account_before_sending_prompt() {
    for (account, allowed, expected) in [
        ("original", json!(true), true),
        ("original", json!(false), false),
        ("original", Value::Null, false),
        ("other", json!(true), false),
    ] {
        let (mut protocol, requests) =
            quota_protocol(Limits::Verify("original".to_owned()), "openai");
        assert_eq!(requests[0]["method"], "account/rateLimits/read");
        let requests = protocol
            .accept(&json!({"id":5,"result":{"accountId":account,"ordinaryUsageAllowed":allowed}}))
            .assert_value();
        if expected {
            assert_eq!(requests[0]["method"], "turn/start");
        } else {
            assert!(requests.is_empty());
            assert!(protocol.decoder.quota_exhausted());
        }
    }
    let (protocol, requests) = quota_protocol(Limits::Verify("original".to_owned()), "gateway");
    assert!(requests.is_empty());
    assert!(protocol.decoder.quota_exhausted());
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

#[test]
fn only_subscription_login_can_recheck_the_blocked_account_before_continuing() {
    for chatgpt in [false, true] {
        let mut protocol = CodexProtocol::new(
            Some("thread"),
            json!({}),
            json!({}),
            (!chatgpt).then_some("api-key"),
        );
        if chatgpt {
            protocol.use_chatgpt(json!({"accessToken":"access","chatgptAccountId":"one"}));
        }
        protocol.limits = Limits::Verify("one".to_owned());
        let init = protocol.accept(&json!({"id":0,"result":{}})).assert_value();
        if !chatgpt {
            assert!(init.is_empty());
            assert!(protocol.decoder.quota_exhausted());
            continue;
        }
        assert_eq!(init[1]["method"], "account/login/start");
        let start = protocol
            .accept(&json!({"id":4,"result":{"type":"chatgptAuthTokens"}}))
            .assert_value();
        assert_eq!(start[0]["method"], "thread/resume");
        let inspect = protocol
            .accept(&json!({"id":1,"result":{"thread":{"id":"thread"},"modelProvider":"openai"}}))
            .assert_value();
        assert_eq!(inspect[0]["method"], "account/rateLimits/read");
        let requests = protocol
            .accept(&json!({"id":5,"result":{"accountId":"one","ordinaryUsageAllowed":true}}))
            .assert_value();
        assert_eq!(requests[0]["method"], "turn/start");
    }
}

#[test]
fn a_settled_subscription_turn_can_refresh_only_while_the_limit_read_is_pending() {
    let mut protocol = protocol(None);
    protocol.use_chatgpt(json!({"accessToken":"access","chatgptAccountId":"one"}));
    protocol.limits = Limits::Inspect;
    for reply in [
        json!({"id":0,"result":{}}),
        json!({"id":4,"result":{"type":"chatgptAuthTokens"}}),
        json!({"id":1,"result":{"modelProvider":"openai","thread":{"id":"thread"}}}),
        json!({"id":2,"error":{"code":-1,"message":"limit","data":{"codexErrorInfo":"usageLimitExceeded"}}}),
    ] {
        protocol.accept(&reply).assert_value();
    }
    assert!(!protocol.can_refresh());
    protocol.inspect_quota().assert_value();
    assert!(protocol.can_refresh());
    let denied = json!({"id":5,"error":{"code":-1,"message":"secret","data":{"codexErrorInfo":"unauthorized"}}});
    assert!(protocol.accept(&denied).assert_value().is_empty());
    assert!(!protocol.can_refresh());
    assert!(matches!(
        protocol.decoder.finish().rejection(),
        Some(crate::native_v2_runner::NodeRunnerError::AuthenticationRequired(detail)) if !detail.contains("secret")
    ));
}
