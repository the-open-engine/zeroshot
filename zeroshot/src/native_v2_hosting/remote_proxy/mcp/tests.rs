use super::*;
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

fn runtime() -> RuntimePlan {
    serde_json::from_value(json!({
        "harness":"codex", "provider":"openai",
        "nodes":{"worker":{"kind":"agent","model":"example","mcp":{"docs":["read"]}}}
    }))
    .assert_value()
}

fn scope() -> UpstreamProxy {
    UpstreamProxy {
        grant: "attempt".into(),
        hosts: vec!["docs.example".into()],
        mcp: Some(json!({
            "taskId":"attempt",
            "requirements":{"worker":{"docs":["read"]}},
            "servers":{"docs":{
                "url":"https://docs.example/mcp",
                "handle":format!("zs_credential_{}", "a".repeat(43)),
                "tools":["read","write"]
            }}
        })),
    }
}

#[test]
fn registered_mcp_accepts_only_the_authenticated_attempt_and_exact_selection() {
    let mut proxy = scope();
    let run = RunId::new("attempt");
    let plan = runtime();
    let bindings = bind(&run, &plan, Some(&mut proxy))
        .assert_value()
        .assert_value();
    assert!(proxy.mcp.is_none());
    let required = plan.mcp_requirements();
    assert!(bindings.resolve(&run, &required).is_some());
    assert!(
        bindings
            .resolve(&RunId::new("another"), &required)
            .is_none()
    );
    assert!(bindings.resolve(&run, &Default::default()).is_none());
    let successor = RunId::new("successor");
    let restored = bindings.for_attempt(&successor);
    assert!(restored.resolve(&run, &required).is_none());
    assert!(restored.resolve(&successor, &required).is_some());
    assert!(bind(&run, &plan, None).is_err());
    assert!(bind(&run, &plan, Some(&mut proxy)).is_err());
    assert_eq!(mcp::discovery(&Registered).harnesses.len(), 5);
}

#[test]
fn registered_mcp_rejects_unbound_endpoints_and_credentials_before_admission() {
    for (pointer, value) in [
        ("/taskId", json!("another")),
        ("/requirements/worker/docs", json!("*")),
        ("/servers/docs/handle", json!("real-token")),
        ("/servers/docs/handle", json!(null)),
        ("/servers/docs/url", json!("https://other.example/mcp")),
        ("/servers/docs/url", json!("https://docs.example:8080/mcp")),
        ("/servers/docs/tools", json!(["write"])),
    ] {
        let mut proxy = scope();
        *proxy
            .mcp
            .as_mut()
            .assert_value()
            .pointer_mut(pointer)
            .assert_value() = value;
        assert!(
            bind(&RunId::new("attempt"), &runtime(), Some(&mut proxy)).is_err(),
            "{pointer}"
        );
    }
}

#[test]
fn registered_mcp_is_optional_for_existing_proxy_envelopes() {
    let original = json!({"grant":"attempt","hosts":["docs.example"]});
    let proxy: UpstreamProxy = serde_json::from_value(original.clone()).assert_value();
    assert!(proxy.mcp.is_none());
    assert_eq!(serde_json::to_value(proxy).assert_value(), original);
}
