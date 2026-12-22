use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::{Value, json};
use zeroshot_engine::native_v2_target_authority::TargetAuthentication;

use super::*;

const REFUSAL: &str =
    "target does not support per-node runtime lanes (openengine.node-runtime-lanes/v1)";

fn descriptor(document: TargetDiscoveryDocument) -> ControllerDescriptor {
    let origin = Url::parse("http://127.0.0.1:8080").assert_value();
    build_controller_descriptor(&origin, document, TargetAuthentication::None).assert_value()
}

fn without_marker() -> ControllerDescriptor {
    descriptor(TargetDiscoveryDocument::direct(TargetAuthentication::None))
}

fn with_marker() -> ControllerDescriptor {
    descriptor(
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_node_runtime_lanes(),
    )
}

fn runtime(worker: Value) -> RuntimePlan {
    serde_json::from_value(json!({
        "harness": "codex",
        "provider": "openai",
        "size": "small",
        "nodes": { "worker": worker }
    }))
    .assert_value()
}

fn lane_bearing(harness: &str, provider: &str) -> RuntimePlan {
    runtime(json!({
        "kind": "agent",
        "lane": { "harness": harness, "provider": provider },
        "model": "opaque-model"
    }))
}

fn lane_free() -> RuntimePlan {
    runtime(json!({ "kind": "agent", "model": "opaque-model" }))
}

#[test]
fn mcp_discovery_rejects_older_targets_and_unqualified_subsets() {
    let agent = |mcp| runtime(json!({"kind":"agent","model":"opaque","mcp":{"issues":mcp}}));
    let subset = agent(json!(["read"]));
    let all = agent(json!("*"));
    assert!(require_runtime_capabilities(&without_marker(), &all).is_err());
    let mut document = TargetDiscoveryDocument::direct(TargetAuthentication::None);
    for (kind, filtering, accepted) in [
        ("unknown", true, false),
        (openengine_cluster_protocol::MANAGED_MCP_KIND, false, false),
        (openengine_cluster_protocol::MANAGED_MCP_KIND, true, true),
    ] {
        document.extensions.managed_mcp = Some(
            serde_json::from_value(json!({
                "kind":kind, "harnesses":{"codex":{"toolFiltering":filtering}}
            }))
            .assert_value(),
        );
        let target = descriptor(document.clone());
        assert_eq!(
            require_runtime_capabilities(&target, &subset).is_ok(),
            accepted
        );
        assert_eq!(
            require_runtime_capabilities(&target, &all).is_ok(),
            kind != "unknown"
        );
        require_runtime_capabilities(&target, &lane_free()).assert_value();
    }
}

#[test]
fn unsupported_targets_refuse_checkpoint_opt_out_before_submission() {
    let mut plan = lane_free();
    plan.workspace_checkpoints = false;
    assert_eq!(
        require_runtime_capabilities(&with_marker(), &plan)
            .assert_error()
            .to_string(),
        "this target does not support disabling workspace checkpoints"
    );
}

#[test]
fn checkpoint_opt_out_requires_its_own_exact_marker() {
    let mut plan = lane_free();
    plan.workspace_checkpoints = false;
    let advertised = TargetDiscoveryDocument::direct(TargetAuthentication::None)
        .with_workspace_checkpoint_opt_out();
    require_runtime_capabilities(&descriptor(advertised.clone()), &plan).assert_value();
    let mut future = advertised;
    future
        .extensions
        .workspace_checkpoint_opt_out
        .as_mut()
        .assert_value()
        .kind = "openengine.workspace-checkpoint-opt-out/v2".to_owned();
    for document in [
        future,
        TargetDiscoveryDocument::direct(TargetAuthentication::None)
            .with_workspace_checkpoints()
            .with_workspace_recovery(),
    ] {
        let controller = descriptor(document);
        assert!(require_runtime_capabilities(&controller, &plan).is_err());
        require_runtime_capabilities(&controller, &lane_free()).assert_value();
    }
}

#[test]
fn lane_bearing_plans_are_refused_by_targets_without_the_exact_marker() {
    let mut other_kind =
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_node_runtime_lanes();
    other_kind
        .extensions
        .node_runtime_lanes
        .as_mut()
        .assert_value()
        .kind = "openengine.node-runtime-lanes/v2".to_owned();
    for controller in [without_marker(), descriptor(other_kind)] {
        for runtime in [
            lane_bearing("claude", "anthropic"),
            lane_bearing("codex", "openai"),
        ] {
            assert_eq!(
                require_node_runtime_lanes(&controller, &runtime)
                    .assert_error()
                    .to_string(),
                REFUSAL
            );
        }
    }
}

#[test]
fn lane_bearing_plans_are_accepted_by_targets_with_the_marker() {
    require_node_runtime_lanes(&with_marker(), &lane_bearing("claude", "anthropic")).assert_value();
}

#[test]
fn lane_free_plans_are_accepted_by_every_target() {
    for controller in [without_marker(), with_marker()] {
        require_node_runtime_lanes(&controller, &lane_free()).assert_value();
    }
}

#[test]
fn target_harness_catalog_checks_default_and_effective_lanes_with_legacy_fallback() {
    use openengine_cluster_protocol::{RuntimeLane, TargetRuntimeHarnessesDiscovery};
    let codex = RuntimeLane::new("codex", "openai").assert_value();
    let opencode = RuntimeLane::new("opencode", "openai").assert_value();
    let only_core = descriptor(
        TargetDiscoveryDocument::direct(TargetAuthentication::None)
            .with_node_runtime_lanes()
            .with_runtime_harnesses(
                TargetRuntimeHarnessesDiscovery::new(vec![codex.clone()]).assert_value(),
            ),
    );
    let mut custom_default = lane_bearing("codex", "openai");
    custom_default.harness = opencode.harness.clone();
    for controller in [without_marker(), only_core] {
        let mut plan = lane_free();
        plan.harness = opencode.harness.clone();
        assert!(require_runtime_capabilities(&controller, &plan).is_err());
    }
    let core_only = descriptor(
        TargetDiscoveryDocument::direct(TargetAuthentication::None)
            .with_node_runtime_lanes()
            .with_runtime_harnesses(
                TargetRuntimeHarnessesDiscovery::new(vec![codex.clone()]).assert_value(),
            ),
    );
    assert!(
        require_runtime_capabilities(&core_only, &custom_default)
            .assert_error()
            .to_string()
            .contains("opencode/openai")
    );
    assert!(require_runtime_capabilities(&core_only, &lane_bearing("opencode", "openai")).is_err());
    require_runtime_capabilities(&without_marker(), &lane_free()).assert_value();
    let enabled = descriptor(
        TargetDiscoveryDocument::direct(TargetAuthentication::None)
            .with_node_runtime_lanes()
            .with_runtime_harnesses(
                TargetRuntimeHarnessesDiscovery::new(vec![codex, opencode]).assert_value(),
            ),
    );
    require_runtime_capabilities(&enabled, &custom_default).assert_value();
    require_runtime_capabilities(&enabled, &lane_bearing("opencode", "openai")).assert_value();
}

#[test]
fn future_harness_catalog_versions_do_not_enable_contributions() {
    use openengine_cluster_protocol::{RuntimeLane, TargetRuntimeHarnessesDiscovery};
    let mut catalog = TargetRuntimeHarnessesDiscovery::new(vec![
        RuntimeLane::new("opencode", "openai").assert_value(),
    ])
    .assert_value();
    catalog.kind = "openengine.runtime-harnesses/v2".to_owned();
    let controller = descriptor(
        TargetDiscoveryDocument::direct(TargetAuthentication::None)
            .with_node_runtime_lanes()
            .with_runtime_harnesses(catalog),
    );
    assert!(controller.runtime_harnesses.is_none());
    assert!(
        require_runtime_capabilities(&controller, &lane_bearing("opencode", "openai")).is_err()
    );
    require_runtime_capabilities(&controller, &lane_free()).assert_value();
}

#[test]
fn decision_plans_require_their_exact_discovery_marker() {
    let plan = runtime(
        json!({"kind":"decision","api":"systemone","model":"opaque-model","minProbability":0.85,
        "uncertainLabel":"uncertain","connections":{"decisions":["DECISION_ENDPOINT","DECISION_API_KEY"]}}),
    );
    let document =
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_decision_models();
    require_runtime_capabilities(&descriptor(document.clone()), &plan).assert_value();
    assert!(require_runtime_capabilities(&without_marker(), &plan).is_err());
    let mut changed = document;
    changed
        .extensions
        .decision_models
        .as_mut()
        .assert_value()
        .kind = "openengine.decision-models/v2".to_owned();
    assert!(require_runtime_capabilities(&descriptor(changed), &plan).is_err());
    require_runtime_capabilities(&without_marker(), &lane_free()).assert_value();
}

#[test]
fn requested_size_is_not_a_client_capability_gate() {
    use openengine_cluster_protocol::{RunSize, RunSizeDescriptor, TargetRunSizesDiscovery};
    let size = RunSize::new("custom-big-box").assert_value();
    let mut plan = lane_free();
    plan.size = Some(size);
    let medium = RunSize::new("medium").assert_value();
    let catalog = TargetRunSizesDiscovery::new(
        Some(medium.clone()),
        vec![RunSizeDescriptor::new(medium, "Target-owned medium box").assert_value()],
    )
    .assert_value();
    for controller in [
        without_marker(),
        descriptor(
            TargetDiscoveryDocument::direct(TargetAuthentication::None).with_run_sizes(catalog),
        ),
        descriptor(
            TargetDiscoveryDocument::direct(TargetAuthentication::None)
                .with_run_sizes(TargetRunSizesDiscovery::new(None, Vec::new()).assert_value()),
        ),
    ] {
        require_runtime_capabilities(&controller, &plan).assert_value();
    }
}

#[test]
fn script_bindings_require_the_exact_marker_and_refuse_durable_effects() {
    let mut script = json!({"kind":"script", "command":["python3", "retrieve.py"]});
    let plan = runtime(script.clone());
    let mut document =
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_script_bindings();
    let supported = descriptor(document.clone());
    require_runtime_capabilities(&supported, &plan).assert_value();
    document
        .extensions
        .script_bindings
        .as_mut()
        .assert_value()
        .kind = "openengine.script-bindings/v2".to_owned();
    for controller in [without_marker(), descriptor(document)] {
        assert!(require_runtime_capabilities(&controller, &plan).is_err());
    }
    script["effect"] = json!({"namespace":"orders", "keyField":"id"});
    let plan = runtime(script);
    require_profile_capabilities(&without_marker(), &plan).assert_value();
    assert_eq!(
        require_runtime_capabilities(&supported, &plan)
            .assert_error()
            .to_string(),
        openengine_cluster_protocol::SCRIPT_EFFECTS_LOCAL_ONLY
    );
}

#[test]
fn explicit_postmortem_requires_the_exact_marker_even_if_disabled() {
    let binding = json!({"kind":"agent","model":"independent"});
    let mut plan = runtime(binding.clone());
    require_runtime_capabilities(&without_marker(), &plan).assert_value();
    let mut document =
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_postmortem_runtime();
    let supported = descriptor(document.clone());
    document
        .extensions
        .postmortem_runtime
        .as_mut()
        .assert_value()
        .kind = "openengine.postmortem-runtime/v2".to_owned();
    for enabled in [true, false] {
        plan.global_agents_mut().postmortem =
            serde_json::from_value(json!({"runtime":binding,"enabled":enabled})).assert_value();
        require_runtime_capabilities(&supported, &plan).assert_value();
        for controller in [without_marker(), descriptor(document.clone())] {
            require_profile_capabilities(&controller, &plan).assert_value();
            let error = require_runtime_capabilities(&controller, &plan).assert_error();
            assert!(
                error
                    .to_string()
                    .contains(openengine_cluster_protocol::POSTMORTEM_RUNTIME_KIND),
                "{error}"
            );
        }
    }
}

#[test]
fn issue_urls_require_their_exact_discovery_marker() {
    let required = RequestCapabilities {
        issue_references: true,
        ..RequestCapabilities::default()
    };
    let document =
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_issue_references();
    require_request_capabilities(&descriptor(document.clone()), required).assert_value();
    assert_eq!(
        require_request_capabilities(&without_marker(), required)
            .assert_error()
            .to_string(),
        "target cannot link issue URLs yet (openengine.issue-references/v1); run locally, or give issueNumber a GitHub issue number or leave it empty"
    );
    let mut changed = document;
    changed
        .extensions
        .issue_references
        .as_mut()
        .assert_value()
        .kind = "openengine.issue-references/v2".to_owned();
    assert!(require_request_capabilities(&descriptor(changed), required).is_err());
    require_request_capabilities(&without_marker(), RequestCapabilities::default()).assert_value();
}

#[test]
fn older_issue_targets_refuse_destination_connections_before_submission() {
    let old = TargetDiscoveryDocument::direct(TargetAuthentication::None).with_issue_delivery();
    let runtime = runtime(
        json!({"kind":"issue_delivery", "connections":{"board":["RESOURCE_PROVIDER","RESOURCE_BASE_URL","GITLAB_TOKEN"]}}),
    );
    let error = require_runtime_capabilities(&descriptor(old.clone()), &runtime).assert_error();
    assert!(
        error
            .to_string()
            .contains(openengine_cluster_protocol::RESOURCE_DELIVERY_KIND),
        "{error}"
    );
    require_runtime_capabilities(&descriptor(old.with_resource_delivery()), &runtime)
        .assert_value();
}
