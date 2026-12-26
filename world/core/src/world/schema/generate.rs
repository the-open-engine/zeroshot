//! Deterministic artifacts from the serde serialization contract, with no Node toolchain in Rust CI.
use super::SnapshotData;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
};

pub fn schema() -> io::Result<Value> {
    let mut generator = schemars::generate::SchemaSettings::draft07()
        .for_serialize()
        .into_generator();
    generator.subschema_for::<super::HarnessIdentity>();
    let generated = generator.into_root_schema_for::<SnapshotData>();
    let mut complete = serde_json::to_value(generated)?;
    let root = complete
        .as_object_mut()
        .ok_or_else(|| io::Error::other("root schema is not an object"))?;
    root.remove("$schema");
    let Some(Value::Object(mut definitions)) = root.remove("definitions") else {
        return Err(io::Error::other("root schema has no definitions"));
    };
    let mut loading = complete.clone();
    loading["title"] = json!("LoadingSnapshot");
    loading["required"] = json!(["schemaVersion", "loading"]);
    loading["properties"]["loading"] = json!({"const": true});
    definitions.insert("SnapshotData".into(), complete);
    definitions.insert("LoadingSnapshot".into(), loading);
    Ok(json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "WorldSnapshot",
        "description": "Snapshot v1, including the initial loading envelope. Marker defines one local JSONL line or POST /api/markers body. Unknown object fields are retained.",
        "anyOf": [{"$ref":"#/definitions/SnapshotData"}, {"$ref":"#/definitions/LoadingSnapshot"}],
        "definitions": definitions,
    }))
}

fn object_type(schema: &Value) -> String {
    let Some(properties) = schema["properties"].as_object() else {
        return format!(
            "Record<string, {}>",
            ts_type(&schema["additionalProperties"])
        );
    };
    let required = schema["required"].as_array().cloned().unwrap_or_default();
    let fields = properties
        .iter()
        .map(|(key, value)| {
            let optional = if required.contains(&json!(key)) {
                ""
            } else {
                "?"
            };
            format!("  {key}{optional}: {};", ts_type(value))
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{{\n{fields}\n}}")
}
fn array_type(schema: &Value) -> String {
    if let Some(items) = schema["items"].as_array() {
        return format!(
            "[{}]",
            items.iter().map(ts_type).collect::<Vec<_>>().join(", ")
        );
    }
    if let Some(size) = schema["maxItems"].as_u64()
        && schema["minItems"].as_u64() == Some(size)
    {
        return format!(
            "[{}]",
            vec![ts_type(&schema["items"]); size as usize].join(", ")
        );
    }
    format!("Array<{}>", ts_type(&schema["items"]))
}
fn joined(values: &[Value], separator: &str) -> String {
    format!(
        "({})",
        values
            .iter()
            .map(ts_type)
            .collect::<Vec<_>>()
            .join(separator)
    )
}
pub(crate) fn ts_type(schema: &Value) -> String {
    if let Some(reference) = schema["$ref"].as_str() {
        // A non-local reference keeps its full text, which the snapshot_contract_is_current test rejects.
        return reference
            .strip_prefix("#/definitions/")
            .unwrap_or(reference)
            .into();
    }
    if let Some(value) = schema.get("const") {
        return value.to_string();
    }
    if let Some(values) = schema["enum"].as_array() {
        return values
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(" | ");
    }
    for (key, separator) in [("anyOf", " | "), ("oneOf", " | "), ("allOf", " & ")] {
        if let Some(values) = schema[key].as_array() {
            return joined(values, separator);
        }
    }
    if let Some(types) = schema["type"].as_array() {
        return joined(
            &types
                .iter()
                .map(|t| {
                    let mut s = schema.clone();
                    s["type"] = t.clone();
                    s
                })
                .collect::<Vec<_>>(),
            " | ",
        );
    }
    atom(schema)
}
fn atom(schema: &Value) -> String {
    match schema["type"].as_str() {
        Some("object") => object_type(schema),
        Some("array") => array_type(schema),
        Some("integer" | "number") => "number".into(),
        Some("string") => "string".into(),
        Some("boolean") => "boolean".into(),
        Some("null") => "null".into(),
        None => unconstrained(schema),
        _ => panic!("unsupported schema in TypeScript generator: {schema}"),
    }
}
fn unconstrained(schema: &Value) -> String {
    if schema == &Value::Bool(false) {
        return "never".into();
    }
    assert!(
        schema.is_null()
            || schema == &Value::Bool(true)
            || schema.as_object().is_some_and(|o| o.is_empty()),
        "unsupported schema: {schema}"
    );
    "unknown".into()
}

const HEADER: &str = "// Generated from Rust by cargo run -p zeroshot-world-core --example snapshot_contract. Do not edit.\n";
fn references(schema: &Value, names: &mut BTreeSet<String>) {
    match schema {
        Value::Object(object) => {
            if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
                names.insert(reference.trim_start_matches("#/definitions/").into());
            }
            for value in object.values() {
                references(value, names);
            }
        }
        Value::Array(values) => {
            for value in values {
                references(value, names);
            }
        }
        _ => (),
    }
}

fn typescript(schema: &Value) -> BTreeMap<String, String> {
    let mut definitions: BTreeMap<_, _> = schema["definitions"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    definitions.insert("WorldSnapshot".into(), schema.clone());
    let mut chunks: Vec<Vec<(String, String, BTreeSet<String>)>> = vec![vec![]];
    let mut owners = BTreeMap::new();
    let mut lines = 0;
    for (name, definition) in definitions {
        let declaration = format!("\nexport type {name} = {};\n", ts_type(&definition));
        if lines + declaration.lines().count() > 300 {
            chunks.push(vec![]);
            lines = 0;
        }
        lines += declaration.lines().count();
        let mut refs = BTreeSet::new();
        references(
            if name == "WorldSnapshot" {
                &definition["anyOf"]
            } else {
                &definition
            },
            &mut refs,
        );
        owners.insert(name.clone(), chunks.len());
        if let Some(chunk) = chunks.last_mut() {
            chunk.push((name, declaration, refs));
        }
    }
    let mut files = BTreeMap::new();
    let mut barrel = HEADER.to_owned();
    for (index, chunk) in chunks.iter().enumerate() {
        let part = index + 1;
        let mut text = HEADER.to_owned();
        let refs: BTreeSet<_> = chunk.iter().flat_map(|(_, _, refs)| refs).collect();
        for name in refs {
            if owners[name] != part {
                text.push_str(&format!(
                    "import type {{ {name} }} from './snapshot-{}';\n",
                    owners[name]
                ));
            }
        }
        for (_, declaration, _) in chunk {
            text.push_str(declaration);
        }
        assert!(
            text.lines().count() <= 450,
            "split oversized generated declarations"
        );
        files.insert(format!("web/src/generated/snapshot-{part}.ts"), text);
        barrel.push_str(&format!("export type * from './snapshot-{part}';\n"));
    }
    files.insert("web/src/generated/snapshot.ts".into(), barrel);
    files
}

pub fn artifacts() -> io::Result<BTreeMap<String, String>> {
    let schema = schema()?;
    let mut files = typescript(&schema);
    files.extend(super::village::artifacts()?);
    files.extend(super::imports::artifacts()?);
    files.extend(http_artifacts::<zeroshot_world_contract::WorldRead>(
        "WorldRead",
        "world-read-v1",
    )?);
    files.extend(zeroshot_world_contract::example::artifacts()?);
    let workspace: super::WorkspaceState =
        serde_json::from_str(include_str!("../../../tests/fixtures/workspace-state.json"))?;
    let mut snapshot = super::SnapshotData {
        schema_version: crate::world::SCHEMA_VERSION,
        ..Default::default()
    }
    .to_value();
    crate::world::compatibility::append(&mut snapshot, std::slice::from_ref(&workspace));
    if let Some(object) = snapshot.as_object_mut() {
        object.remove("workspaces");
    }
    files.insert("web/src/generated/workspace-fixture.ts".into(), format!(
        "// Generated by the snapshot_contract example. Do not edit.\nimport type {{ SnapshotData, WorkspaceState }} from './snapshot';\n\nexport const workspaceState = {} satisfies WorkspaceState & Record<string, unknown>;\n\nexport const workspaceFixture: SnapshotData = {{ ...{}, workspaces: [workspaceState] }};\n",
        serde_json::to_string_pretty(&workspace)?, serde_json::to_string_pretty(&snapshot)?
    ));
    let mut activity = workspace.clone();
    activity.runs[0].state = Some("running".into());
    activity.runs[0].started = Some("2026-01-01T00:00:00Z".into());
    activity.executions[1].state = Some("running".into());
    activity.executions[2].state = Some("running".into());
    let mut snapshot = super::SnapshotData {
        schema_version: crate::world::SCHEMA_VERSION,
        ..Default::default()
    }
    .to_value();
    crate::world::compatibility::append(&mut snapshot, std::slice::from_ref(&activity));
    if let Some(object) = snapshot.as_object_mut() {
        object.remove("workspaces");
    }
    files
        .entry("web/src/generated/workspace-fixture.ts".into())
        .or_default()
        .push_str(&format!(
            "\nexport const workspaceActivityState = {} satisfies WorkspaceState & Record<string, unknown>;\n\nexport const workspaceActivityFixture: SnapshotData = {{ ...{}, workspaces: [workspaceActivityState] }};\n",
            serde_json::to_string_pretty(&activity)?,
            serde_json::to_string_pretty(&snapshot)?
        ));
    let agent_schema = schemars::generate::SchemaSettings::draft07()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<crate::agents::AgentFeedPayload>();
    files.insert(
        "docs/agent-feed-v1.schema.json".into(),
        format!("{}\n", serde_json::to_string_pretty(&agent_schema)?),
    );
    let feed_schema = schemars::generate::SchemaSettings::draft07()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<crate::feeds::FactoryFeedPayload>();
    files.insert(
        "docs/factory-feed-v1.schema.json".into(),
        format!("{}\n", serde_json::to_string_pretty(&feed_schema)?),
    );
    files.insert(
        "docs/snapshot-v1.schema.json".into(),
        format!("{}\n", serde_json::to_string_pretty(&schema)?),
    );
    Ok(files)
}

pub fn write(root: &Path) -> io::Result<()> {
    let artifacts = artifacts()?;
    for path in generated_files(root)? {
        if !artifacts.contains_key(&path) {
            std::fs::remove_file(root.join(path))?;
        }
    }
    for (path, content) in artifacts {
        let file = root.join(path);
        let parent = file
            .parent()
            .ok_or_else(|| io::Error::other("artifact has no folder"))?;
        std::fs::create_dir_all(parent)?;
        std::fs::write(file, content)?;
    }
    Ok(())
}

fn generated_files(root: &Path) -> io::Result<Vec<String>> {
    let directory = root.join("web/src/generated");
    if !directory.exists() {
        return Ok(vec![]);
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with("snapshot") && name.ends_with(".ts") {
            files.push(format!("web/src/generated/{name}"));
        }
    }
    Ok(files)
}

/// Emit a standalone HTTP contract using the same schema and TypeScript translation.
pub(super) fn http_artifacts<T: schemars::JsonSchema>(
    name: &str,
    stem: &str,
) -> io::Result<BTreeMap<String, String>> {
    let schema = schemars::generate::SchemaSettings::draft07()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<T>();
    let schema = serde_json::to_value(schema)?;
    let mut ts = "// Generated from Rust by cargo run -p zeroshot-world-core --example snapshot_contract. Do not edit.\n".to_owned();
    if let Some(definitions) = schema["definitions"].as_object() {
        for (name, definition) in definitions {
            ts.push_str(&format!(
                "\nexport type {name} = {};\n",
                ts_type(definition)
            ));
        }
    }
    ts.push_str(&format!("\nexport type {name} = {};\n", ts_type(&schema)));
    Ok(BTreeMap::from([
        (format!("web/src/generated/{stem}.ts"), ts),
        (
            format!("docs/{stem}.schema.json"),
            format!("{}\n", serde_json::to_string_pretty(&schema)?),
        ),
    ]))
}

#[cfg(test)]
mod tests {
    fn assert_extension_storage(value: &serde_json::Value, path: &str) {
        match value {
            serde_json::Value::Object(object) => {
                if value["type"] == "object" && object.contains_key("properties") {
                    assert_eq!(
                        value["additionalProperties"], true,
                        "{path}: object records must derive extension storage from a flattened extra map"
                    );
                }
                for (key, child) in object {
                    assert_extension_storage(child, &format!("{path}/{key}"));
                }
            }
            serde_json::Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    assert_extension_storage(child, &format!("{path}/{index}"));
                }
            }
            _ => {}
        }
    }

    #[test]
    fn snapshot_object_records_declare_extension_storage() {
        assert_extension_storage(&super::schema().unwrap(), "snapshot");
    }

    #[test]
    fn snapshot_contract_is_current() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let artifacts = super::artifacts().unwrap();
        for path in super::generated_files(&root).unwrap() {
            assert!(
                artifacts.contains_key(&path),
                "obsolete generated artifact {path}"
            );
        }
        for (path, expected) in artifacts {
            assert_eq!(
                std::fs::read_to_string(root.join(&path))
                    .unwrap_or_default()
                    .replace("\r\n", "\n"),
                expected,
                "{path} is stale; run cargo run -p zeroshot-world-core --example snapshot_contract"
            );
        }
    }
}
