use super::*;
use serde_json::json;

#[test]
fn memory_is_opt_out_with_independent_repository_and_graph_controls() {
    let config: ActiveMemoryConfig = serde_json::from_value(json!({})).expect("valid default");
    assert!(config.repository && config.graph);
    assert_eq!(config.node_injection_tokens, 16_000);
    assert_eq!(config.hook_injection_tokens, 8_000);
    assert_eq!(GlobalAgentsConfig::default().postmortem.timeout_ms, 600_000);
    let config: ActiveMemoryConfig =
        serde_json::from_value(json!({"graph": false})).expect("valid opt out");
    assert!(config.repository && !config.graph);
    assert!(config.enabled());
    assert!(
        !ActiveMemoryConfig {
            repository: false,
            graph: false,
            ..Default::default()
        }
        .enabled()
    );
}

#[test]
fn memory_settings_reject_unbounded_budgets_and_unknown_global_agents() {
    for field in ["nodeInjectionTokens", "hookInjectionTokens"] {
        for limit in [0, 64_001, u32::MAX] {
            let mut value = json!({});
            value[field] = json!(limit);
            assert!(serde_json::from_value::<ActiveMemoryConfig>(value).is_err());
        }
    }
    assert!(serde_json::from_value::<ActiveMemoryConfig>(json!({"budgetBytes":512})).is_err());
    assert!(serde_json::from_value::<GlobalAgentsConfig>(json!({"custom":{}})).is_err());
    for timeout in [0, 600_001, u32::MAX] {
        assert!(
            serde_json::from_value::<GlobalAgentsConfig>(
                json!({"postmortem":{"timeoutMs":timeout}})
            )
            .is_err()
        );
    }
}

#[test]
fn postmortem_inherits_a_named_agent_without_accepting_provider_credentials() {
    let config: GlobalAgentsConfig =
        serde_json::from_value(json!({"postmortem":{"sourceNode":"worker","enabled":false}}))
            .expect("valid built in");
    assert_eq!(
        config.postmortem.source_node.as_ref().map(NodeName::as_str),
        Some("worker")
    );
    assert!(!config.postmortem.enabled);
    assert!(
        serde_json::from_value::<GlobalAgentsConfig>(json!({"postmortem":{"model":"invented"}}))
            .is_err()
    );
    assert!(
        serde_json::from_value::<GlobalAgentsConfig>(json!({"postmortem":{"apiKey":"secret"}}))
            .is_err()
    );
}

#[test]
fn injection_token_limits_are_independent_and_round_trip_at_the_safety_bound() {
    let config: ActiveMemoryConfig = serde_json::from_value(json!({
        "nodeInjectionTokens":64_000, "hookInjectionTokens":1
    }))
    .expect("bounded independent limits");
    assert!(config.validate().is_ok());
    let encoded = serde_json::to_value(&config).expect("serializable config");
    assert_eq!(encoded["nodeInjectionTokens"], 64_000);
    assert_eq!(encoded["hookInjectionTokens"], 1);
    assert!(encoded.get("budgetBytes").is_none());
    let invalid = ActiveMemoryConfig {
        node_injection_tokens: 0,
        ..config.clone()
    };
    assert!(invalid.validate().is_err());
    let invalid = ActiveMemoryConfig {
        hook_injection_tokens: 64_001,
        ..config
    };
    assert!(invalid.validate().is_err());
}

#[test]
fn postmortem_runtime_is_an_isolated_agent_or_a_source_reference() {
    let schema = schemars::schema_for!(PostmortemConfig);
    let validator = jsonschema::validator_for(schema.as_value()).unwrap();
    let agent = json!({"kind":"agent","model":"critic"});
    for config in [
        json!({}),
        json!({"sourceNode":"worker"}),
        json!({"runtime":agent}),
    ] {
        assert!(validator.is_valid(&config));
        serde_json::from_value::<PostmortemConfig>(config)
            .unwrap()
            .validate()
            .unwrap();
    }
    for config in [
        json!({"runtime":agent,"sourceNode":"worker"}),
        json!({"runtime":{"kind":"request"}}),
        json!({"runtime":{"kind":"agent","model":"critic","mcp":{"issues":["read"]}}}),
        json!({"runtime":{"kind":"agent","model":"critic","sessionScope":"node_instance"}}),
    ] {
        assert!(!validator.is_valid(&config));
        assert!(
            serde_json::from_value::<PostmortemConfig>(config)
                .unwrap()
                .validate()
                .is_err()
        );
    }
}

#[test]
fn only_active_postmortems_add_lanes_and_connections() {
    let mut runtime: crate::RuntimePlan = serde_json::from_value(json!({
        "harness":"codex","provider":"openai","nodes":{"wait":{"kind":"request"}},
        "globalAgents":{"postmortem":{"runtime":{"kind":"agent","model":"critic",
            "lane":{"harness":"claude","provider":"anthropic"},
            "connections":{"review":["ANTHROPIC_API_KEY"]}}}}
    }))
    .unwrap();
    assert_eq!(runtime.lanes().len(), 1);
    assert!(runtime.has_lane_overrides());
    assert_eq!(runtime.connection_requirements().len(), 1);
    assert_eq!(runtime.nodes().len(), 1);
    assert_eq!(runtime.execution_bindings_mut().count(), 2);
    for enabled in [false, true] {
        runtime.global_agents.postmortem.enabled = enabled;
        runtime.active_memory.repository = !enabled;
        runtime.active_memory.graph = !enabled;
        assert!(runtime.lanes().is_empty());
        assert!(!runtime.has_lane_overrides());
        assert!(runtime.connection_requirements().is_empty());
        assert_eq!(runtime.execution_bindings_mut().count(), 1);
        assert!(runtime.global_agents.postmortem.runtime.is_some());
    }
}

#[test]
fn handoff_reconciliation_has_a_separate_isolated_runtime_even_without_memory() {
    let config = json!({
        "runtime":{"kind":"agent", "model":"repair","effort":"medium",
            "lane":{"harness":"claude","provider":"anthropic"},
            "connections":{"review":["ANTHROPIC_API_KEY"]}},
        "instructions":"Keep lockfiles consistent."
    });
    let schema = schemars::schema_for!(HandoffReconciliationConfig);
    let validator = jsonschema::validator_for(schema.as_value()).unwrap();
    assert!(validator.is_valid(&config));
    let mut runtime: crate::RuntimePlan = serde_json::from_value(json!({
        "harness":"codex","provider":"openai","nodes":{"wait":{"kind":"request"}},
        "globalAgents":{"handoffReconciliation":config}
    }))
    .unwrap();
    runtime.active_memory.repository = false;
    runtime.active_memory.graph = false;
    let agent = &runtime.global_agents.handoff_reconciliation;
    assert!(agent.validate().is_ok());
    assert_eq!(
        agent.instructions.as_ref().unwrap().as_str(),
        "Keep lockfiles consistent."
    );
    let lanes = runtime.lanes();
    assert_eq!(lanes.len(), 1);
    assert_eq!(runtime.connection_requirements().len(), 1);
    assert_eq!(runtime.execution_bindings_mut().count(), 2);
    assert_eq!(
        runtime,
        serde_json::from_value(serde_json::to_value(&runtime).unwrap()).unwrap()
    );
    for rejected in [
        json!({"runtime":config["runtime"], "sourceNode":"worker"}),
        json!({"runtime":{"kind":"request"}}),
        json!({"runtime":{"kind":"agent","model":"repair","sessionScope":"node_instance"}}),
        json!({"runtime":{"kind":"agent","model":"repair","mcp":{"issues":["read"]}}}),
    ] {
        assert!(!validator.is_valid(&rejected));
        assert!(
            serde_json::from_value::<HandoffReconciliationConfig>(rejected)
                .unwrap()
                .validate()
                .is_err()
        );
    }
}
