use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{Value, json};

use super::*;

fn runtime(harness: &str, provider: &str, connections: Value) -> RuntimePlan {
    serde_json::from_value(json!({
        "harness": harness,
        "provider": provider,
        "size": "medium",
        "nodes": {
            "worker": {
                "kind": "agent",
                "model": "provider-owned-model",
                "connections": connections
            },
            "deliver": {
                "kind": "git_delivery",
                "connections": {"github": ["GH_TOKEN"]}
            }
        }
    }))
    .assert_value()
}

fn requirements(runtime: &RuntimePlan) -> Value {
    serde_json::to_value(runtime.connection_requirements()).assert_value()
}

fn mixed_runtime(worker: Value, reviewer: Value, router: Value) -> RuntimePlan {
    serde_json::from_value(json!({
        "harness": "codex",
        "provider": "openai",
        "size": "medium",
        "nodes": {
            "worker": {
                "kind": "agent",
                "model": "provider-owned-model",
                "connections": worker
            },
            "reviewer": {
                "kind": "agent",
                "lane": {"harness": "claude", "provider": "anthropic"},
                "model": "provider-owned-model",
                "connections": reviewer
            },
            "router": {
                "kind": "agent",
                "lane": {"harness": "codex", "provider": "openrouter"},
                "model": "provider-owned-model",
                "connections": router
            },
            "deliver": {
                "kind": "git_delivery",
                "connections": {"github": ["GH_TOKEN"]}
            }
        }
    }))
    .assert_value()
}

fn node_connections(runtime: &RuntimePlan) -> Value {
    Value::Object(
        runtime
            .nodes()
            .iter()
            .map(|(name, binding)| {
                (
                    name.as_str().to_owned(),
                    serde_json::to_value(binding.declared_connections()).assert_value(),
                )
            })
            .collect(),
    )
}

#[test]
fn native_local_lanes_do_not_invent_provider_connections() {
    for (harness, provider) in [
        ("codex", "openai"),
        ("claude", "anthropic"),
        ("copilot", "github"),
        ("pi", "anthropic"),
        ("pi", "openai"),
        ("pi", "google"),
        ("antigravity", "google"),
    ] {
        let mut runtime = runtime(harness, provider, json!({}));
        materialize_provider_access(&mut runtime, ProviderAccessPlacement::Local).assert_value();
        assert_eq!(requirements(&runtime), json!({"github":["GH_TOKEN"]}));
    }
}

#[test]
fn contained_and_non_native_lanes_receive_canonical_fallbacks() {
    for (harness, provider, placement, expected) in [
        (
            "codex",
            "openai",
            ProviderAccessPlacement::Contained,
            json!({"openai":["OPENAI_API_KEY"]}),
        ),
        (
            "claude",
            "anthropic",
            ProviderAccessPlacement::Contained,
            json!({"anthropic":["ANTHROPIC_API_KEY"]}),
        ),
        (
            "copilot",
            "github",
            ProviderAccessPlacement::Contained,
            json!({"github":["COPILOT_GITHUB_TOKEN"]}),
        ),
        (
            "codex",
            "openrouter",
            ProviderAccessPlacement::Local,
            json!({"openrouter":["OPENROUTER_API_KEY"]}),
        ),
        (
            "claude",
            "bedrock",
            ProviderAccessPlacement::Local,
            json!({"bedrock":["AWS_BEARER_TOKEN_BEDROCK","AWS_REGION"]}),
        ),
        (
            "claude",
            "foundry",
            ProviderAccessPlacement::Contained,
            json!({"foundry":["AZURE_FOUNDRY_API_KEY","AZURE_FOUNDRY_RESOURCE"]}),
        ),
        (
            "codex",
            "foundry",
            ProviderAccessPlacement::Local,
            json!({"foundry":["AZURE_FOUNDRY_API_KEY","AZURE_FOUNDRY_RESOURCE"]}),
        ),
        (
            "pi",
            "anthropic",
            ProviderAccessPlacement::Contained,
            json!({"anthropic":["ANTHROPIC_API_KEY"]}),
        ),
        (
            "pi",
            "google",
            ProviderAccessPlacement::Contained,
            json!({"google":["GEMINI_API_KEY"]}),
        ),
        (
            "antigravity",
            "google",
            ProviderAccessPlacement::Contained,
            json!({"google":["GEMINI_API_KEY"]}),
        ),
        (
            "pi",
            "openrouter",
            ProviderAccessPlacement::Local,
            json!({"openrouter":["OPENROUTER_API_KEY"]}),
        ),
        (
            "pi",
            "bedrock",
            ProviderAccessPlacement::Local,
            json!({"bedrock":["AWS_BEARER_TOKEN_BEDROCK","AWS_REGION"]}),
        ),
        (
            "pi",
            "gateway",
            ProviderAccessPlacement::Contained,
            json!({"gateway":["GATEWAY_BASE_URL","GATEWAY_API_KEY","GATEWAY_API"]}),
        ),
    ] {
        let mut runtime = runtime(harness, provider, json!({}));
        materialize_provider_access(&mut runtime, placement).assert_value();
        let mut expected = expected.as_object().assert_value().clone();
        let github = expected
            .entry("github".to_owned())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .assert_value();
        github.push(json!("GH_TOKEN"));
        // Requirements are a sorted set, so every field list is compared in that order.
        for fields in expected.values_mut().filter_map(Value::as_array_mut) {
            fields.sort_by_key(ToString::to_string);
        }
        assert_eq!(requirements(&runtime), Value::Object(expected));
    }
}

#[test]
fn authored_access_wins_and_partial_connections_receive_only_missing_fields() {
    let mut codex = runtime("codex", "openai", json!({"internal":["CODEX_API_KEY"]}));
    materialize_provider_access(&mut codex, ProviderAccessPlacement::Contained).assert_value();
    assert_eq!(
        requirements(&codex),
        json!({"github":["GH_TOKEN"],"internal":["CODEX_API_KEY"]})
    );

    let mut gateway = runtime(
        "claude",
        "gateway",
        json!({"internal":["GATEWAY_BASE_URL"]}),
    );
    materialize_provider_access(&mut gateway, ProviderAccessPlacement::Contained).assert_value();
    materialize_provider_access(&mut gateway, ProviderAccessPlacement::Contained).assert_value();
    assert_eq!(
        requirements(&gateway),
        json!({
            "gateway":["GATEWAY_API_KEY"],
            "github":["GH_TOKEN"],
            "internal":["GATEWAY_BASE_URL"]
        })
    );
}

#[test]
fn partial_foundry_connections_complete_the_endpoint_form_already_declared() {
    for harness in ["codex", "claude"] {
        let mut base_url = runtime(
            harness,
            "foundry",
            json!({"internal":["AZURE_FOUNDRY_BASE_URL"]}),
        );
        materialize_provider_access(&mut base_url, ProviderAccessPlacement::Contained)
            .assert_value();
        assert_eq!(
            requirements(&base_url),
            json!({
                "foundry":["AZURE_FOUNDRY_API_KEY"],
                "github":["GH_TOKEN"],
                "internal":["AZURE_FOUNDRY_BASE_URL"]
            })
        );

        let mut resource = runtime(
            harness,
            "foundry",
            json!({"internal":["AZURE_FOUNDRY_RESOURCE"]}),
        );
        materialize_provider_access(&mut resource, ProviderAccessPlacement::Contained)
            .assert_value();
        assert_eq!(
            requirements(&resource),
            json!({
                "foundry":["AZURE_FOUNDRY_API_KEY"],
                "github":["GH_TOKEN"],
                "internal":["AZURE_FOUNDRY_RESOURCE"]
            })
        );

        let mut key_only = runtime(
            harness,
            "foundry",
            json!({"internal":["AZURE_FOUNDRY_API_KEY"]}),
        );
        materialize_provider_access(&mut key_only, ProviderAccessPlacement::Contained)
            .assert_value();
        assert_eq!(
            requirements(&key_only),
            json!({
                "foundry":["AZURE_FOUNDRY_RESOURCE"],
                "github":["GH_TOKEN"],
                "internal":["AZURE_FOUNDRY_API_KEY"]
            })
        );
    }
}

#[test]
fn mixed_lanes_materialize_each_node_from_its_own_effective_lane() {
    let mut local = mixed_runtime(json!({}), json!({}), json!({}));
    materialize_provider_access(&mut local, ProviderAccessPlacement::Local).assert_value();
    assert_eq!(
        node_connections(&local),
        json!({
            "deliver":{"github":["GH_TOKEN"]},
            "reviewer":{},
            "router":{"openrouter":["OPENROUTER_API_KEY"]},
            "worker":{}
        })
    );
    assert_eq!(
        requirements(&local),
        json!({"github":["GH_TOKEN"],"openrouter":["OPENROUTER_API_KEY"]})
    );

    let mut contained = mixed_runtime(json!({}), json!({}), json!({}));
    materialize_provider_access(&mut contained, ProviderAccessPlacement::Contained).assert_value();
    assert_eq!(
        node_connections(&contained),
        json!({
            "deliver":{"github":["GH_TOKEN"]},
            "reviewer":{"anthropic":["ANTHROPIC_API_KEY"]},
            "router":{"openrouter":["OPENROUTER_API_KEY"]},
            "worker":{"openai":["OPENAI_API_KEY"]}
        })
    );
    assert_eq!(
        requirements(&contained),
        json!({
            "anthropic":["ANTHROPIC_API_KEY"],
            "github":["GH_TOKEN"],
            "openai":["OPENAI_API_KEY"],
            "openrouter":["OPENROUTER_API_KEY"]
        })
    );
}

#[test]
fn authored_access_wins_only_when_it_fits_the_node_lane() {
    let mut runtime = mixed_runtime(
        json!({"internal":["CODEX_API_KEY"]}),
        json!({"internal":["OPENAI_API_KEY"]}),
        json!({"internal":["OPENROUTER_API_KEY"]}),
    );
    materialize_provider_access(&mut runtime, ProviderAccessPlacement::Contained).assert_value();
    assert_eq!(
        node_connections(&runtime),
        json!({
            "deliver":{"github":["GH_TOKEN"]},
            "reviewer":{"anthropic":["ANTHROPIC_API_KEY"],"internal":["OPENAI_API_KEY"]},
            "router":{"internal":["OPENROUTER_API_KEY"]},
            "worker":{"internal":["CODEX_API_KEY"]}
        })
    );
    assert_eq!(
        requirements(&runtime),
        json!({
            "anthropic":["ANTHROPIC_API_KEY"],
            "github":["GH_TOKEN"],
            "internal":["CODEX_API_KEY","OPENAI_API_KEY","OPENROUTER_API_KEY"]
        })
    );
}

fn with_chatgpt(runtime: RuntimePlan) -> RuntimePlan {
    let mut plan = serde_json::to_value(runtime).assert_value();
    plan["nodes"]["worker"]["harnessConfig"] = json!({"options":{"auth":"chatgpt"}});
    serde_json::from_value(plan).assert_value()
}

#[test]
fn chatgpt_skips_only_the_selected_direct_nodes_implicit_key() {
    let mut plan = with_chatgpt(mixed_runtime(json!({}), json!({}), json!({})));
    let direct = HarnessRegistry::direct(true);
    direct.validate_runtime(&plan).assert_value();
    materialize_provider_access_with_registry(
        &mut plan,
        ProviderAccessPlacement::Contained,
        &direct,
    )
    .assert_value();
    assert_eq!(
        requirements(&plan),
        json!({
            "github":["GH_TOKEN"],"openrouter":["OPENROUTER_API_KEY"],"anthropic":["ANTHROPIC_API_KEY"]
        })
    );
    for registry in [HarnessRegistry::core(), HarnessRegistry::direct(false)] {
        assert!(registry.validate_runtime(&plan).is_err());
        assert!(
            materialize_provider_access_with_registry(
                &mut plan,
                ProviderAccessPlacement::Contained,
                &registry
            )
            .is_err()
        );
    }
    assert!(materialize_provider_access(&mut plan, ProviderAccessPlacement::Local).is_err());
}

#[test]
fn chatgpt_rejects_other_lanes_credentials_endpoints_and_launcher_overrides() {
    let registry = HarnessRegistry::direct(true);
    for (harness, provider) in [("codex", "openrouter"), ("pi", "openai")] {
        assert!(
            registry
                .validate_runtime(&with_chatgpt(runtime(harness, provider, json!({}))))
                .is_err()
        );
    }
    for field in [
        "CODEX_API_KEY",
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "NODE_OPTIONS",
        "LD_PRELOAD",
    ] {
        let plan = with_chatgpt(runtime("codex", "openai", json!({"custom":[field]})));
        assert!(registry.validate_runtime(&plan).is_err(), "{field}");
    }
    let plan = with_chatgpt(runtime("codex", "openai", json!({})));
    let environment =
        serde_json::from_value(json!({"variables":{"OPENAI_BASE_URL":"https://example.invalid"}}))
            .assert_value();
    assert!(
        crate::native_v2_admission::validate_run_environment(&plan, Some(&environment)).is_err()
    );
}
