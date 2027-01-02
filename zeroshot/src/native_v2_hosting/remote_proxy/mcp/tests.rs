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
        cli: None,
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

#[tokio::test]
async fn registered_siblings_keep_independent_proxy_mcp_and_cli_logins() {
    use super::super::{Attempt, add_cli, environment, finish};
    let a = RunId::new(uuid::Uuid::now_v7().to_string());
    let b = RunId::new(uuid::Uuid::now_v7().to_string());
    let plan = runtime();
    let required = plan.mcp_requirements();
    let make = |id: &RunId| {
        let mut grant = scope();
        grant.mcp.as_mut().assert_value()["taskId"] = json!(id);
        let launcher = tempfile::tempdir().assert_value();
        let path = launcher.path().to_owned();
        let attempt = Attempt {
            run: id.clone(),
            values: BTreeMap::from([("HTTPS_PROXY".into(), id.as_str().to_owned())]),
            listener: tokio::spawn(std::future::pending()),
            launcher: Some(launcher),
            mcp: bind(id, &plan, Some(&mut grant)).assert_value(),
        };
        (attempt, path)
    };
    let (first, first_path) = make(&a);
    let (second, second_path) = make(&b);
    first.activate(&a).assert_value();
    second.activate(&b).assert_value();
    assert!(make(&a).0.activate(&a).is_err());
    let check = |run: &RunId, path: &std::path::Path| {
        let mut vars = environment(run);
        assert_eq!(vars["HTTPS_PROXY"], run.as_str());
        add_cli(run, &mut vars);
        assert!(vars["PATH"].starts_with(path.to_str().assert_value()));
        assert!(Registered.resolve(run, &required).is_some());
        assert!(path.exists());
    };
    check(&a, &first_path);
    check(&b, &second_path);
    finish(&a);
    finish(&a);
    assert!(environment(&a).is_empty());
    assert!(Registered.resolve(&a, &required).is_none());
    assert!(!first_path.exists());
    check(&b, &second_path);
    finish(&b);
    assert!(!second_path.exists());
}
