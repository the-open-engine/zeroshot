//! Validate the actual --json result in the existing offline fixtures, without another process.
use serde_json::{Value, json};
use std::sync::LazyLock;

static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../docs/snapshot-v1.schema.json")).unwrap()
});
static VALIDATOR: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| jsonschema::validator_for(&SCHEMA).unwrap());

pub(super) fn validate(snapshot: &Value) {
    let errors: Vec<_> = VALIDATOR
        .iter_errors(snapshot)
        .map(|e| e.to_string())
        .collect();
    assert!(
        errors.is_empty(),
        "published snapshot violates snapshot-v1.schema.json: {errors:#?}"
    );
}

#[test]
fn contract_checks_nested_records_and_accepts_additive_fields() {
    let mut data: Value =
        serde_json::from_str(include_str!("../../../core/tests/fixtures/world-v1.json")).unwrap();
    data["future"] = json!({"version": 2});
    data["factories"][0]["checkoutRoot"] = Value::Null;
    data["factories"][0]["future"] = json!([1, 2]);
    data["externalAgents"] = json!([{"id":"a", "title":"Agent", "future":{"nested":true}}]);
    data["factories"][0]["settlement"] = json!({"future":{"value":true}});
    data["externalAgents"][0]["checkoutRoot"] = Value::Null;
    data["expeditions"][0]["checkoutRoot"] = Value::Null;
    validate(&data);
    let round = zeroshot_world_core::world::WorldSnapshot::from_value(data.clone())
        .unwrap()
        .to_value();
    assert_eq!(
        round, data,
        "unknown fields and explicit null checkout survive"
    );
    for (path, bad) in [
        ("/schemaVersion", json!(2)),
        (
            "/factories/0/settlement",
            json!({"timeline":[{"at":"now", "total":"wrong"}]}),
        ),
        ("/externalAgents/0/observations", json!([{"atMs":"wrong"}])),
        (
            "/expeditionTimeline",
            json!([{"run":23,"title":"wrong id"}]),
        ),
        ("/markers", json!([{"id":"m","repo":"r","at":"now"}])),
    ] {
        let mut broken = data.clone();
        // These properties need not exist in the additive fixture yet.
        let (parent, key) = path.rsplit_once('/').unwrap();
        broken
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(key.into(), bad);
        assert!(
            !VALIDATOR.is_valid(&broken),
            "schema accepted invalid {path}"
        );
    }
    assert!(VALIDATOR.is_valid(&json!({"loading":true})));
    assert!(!VALIDATOR.is_valid(&json!({"loading":false})));
    assert!(!VALIDATOR.is_valid(&json!({"loading":true,"factories":123})));
}

#[test]
fn factory_cli_and_server_preserve_numeric_config_and_graph_extensions() {
    use super::*;
    let mut f = Fixture::new();
    let config = f.root.join("factory.toml");
    fs::write(&config, "# offline factory descriptor").unwrap();
    let bin = f.home.join("bin/dark-factory");
    fs::write(&bin, "#!/bin/sh\n/bin/cat \"$HOME/factory-response\"\n").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    f.env.insert(
        "ZEROSHOT_DARK_FACTORY_BIN".into(),
        bin.to_str().unwrap().into(),
    );
    let graph = json!({"kind":"seq", "future":1, "items":[
        {"kind":"node", "name":"work", "future":{"color":"red"}},
        {"kind":"par", "future":2, "branches":[
            {"kind":"loop", "future":3, "body":{
                "kind":"branch", "future":4, "main":{"kind":"node","name":"review","future":5}
            }}
        ]}
    ]});
    let mut raw = json!({"version":1, "runs":[], "factories":[{
        "config":{"name":"fixture", "source":config, "stateDir":f.root,
            "ledger":f.root.join("ledger"), "claimsFile":f.root.join("claims"),
            "appliedFile":f.root.join("applied"), "lanes":[{"name":"main","checkout":f.cwd}]},
        "status":{"factory":"fixture","lanes":[]}, "graph":graph
    }]});
    for hours in [4.0, 0.5] {
        if hours != 4.0 {
            raw["factories"][0]["config"]["stallHours"] = json!(hours);
        }
        write(&f.home.join("factory-response"), raw.clone());
        let data = f.snapshot(&[config.to_str().unwrap()]);
        assert_eq!(data["factories"][0]["stallConfig"]["hours"], hours);
        assert_eq!(data["factories"][0]["graph"], graph);
    }
    let server = f.server(&[config.to_str().unwrap()]);
    let data = server.until(|s| s.get("loading").is_none() && s.get("hydrating").is_none());
    validate(&data);
    assert_eq!(data["factories"][0]["stallConfig"]["hours"], 0.5);
    assert_eq!(data["factories"][0]["graph"], graph);
}

#[test]
fn nested_extensions_survive_the_snapshot_contract() {
    let data: Value = serde_json::from_str(include_str!(
        "../../../core/tests/fixtures/snapshot-extensions.json"
    ))
    .unwrap();
    validate(&data);
    let round = zeroshot_world_core::world::WorldSnapshot::from_value(data.clone())
        .unwrap()
        .to_value();
    assert_eq!(
        round, data,
        "nested extensions must reach outside consumers unchanged"
    );
    validate(&round);
}
