//! V5 projection of authenticated history. Private ledger envelopes are decoded before this
//! boundary; authored graph, input, output and log text are never searched or rewritten.
use openengine_cluster_protocol::{Cursor, RunId};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use crate::native_v2_observability::lineage::{run_position, split_cursor};

fn position(root: &RunId, owner: &RunId, value: &mut Value) {
    if let Some(cursor) = value.as_str() {
        let cursor = Cursor::new(cursor);
        let (owner, cursor) = split_cursor(&cursor).unwrap_or_else(|| (owner.clone(), cursor));
        *value = json!(run_position(root, &owner, &cursor));
    }
}

fn context(root: &RunId, owner: &RunId, value: &mut Value) {
    if let Some(primary) = value.get_mut("primary") {
        diagnostic(root, owner, primary);
    }
    for name in ["recorded", "verifiers"] {
        if let Some(records) = value.get_mut(name).and_then(Value::as_array_mut) {
            for record in records {
                diagnostic(root, owner, record);
            }
        }
    }
}

fn diagnostic(root: &RunId, owner: &RunId, value: &mut Value) {
    if let Some(cursor) = value.get_mut("cursor") {
        position(root, owner, cursor);
    }
    if let Some(fields) = value.as_object_mut() {
        fields.remove("partId");
        fields.remove("runCursor");
    }
}

fn state(root: &RunId, owner: &RunId, body: &mut Value) {
    if let Some(failure) = body.get_mut("runtimeFailure") {
        position(root, owner, &mut failure["atCursor"]);
        if let Some(context_value) = failure.get_mut("context") {
            context(root, owner, context_value);
        }
        if let Some(fields) = failure.as_object_mut() {
            fields.remove("partId");
            fields.remove("runCursor");
        }
    }
    if let Some(value) = body.pointer_mut("/terminal/context") {
        context(root, owner, value);
    }
}

/// Content identity of the admitted definition, independent of the worker that readmitted it.
pub fn definition_id(body: &Value) -> String {
    let document = json!([
        body["graph"],
        body["runtime"],
        body["initialInput"],
        body["source"]
    ]);
    format!("d5-{:x}", Sha256::digest(document.to_string().as_bytes()))
}

pub(crate) fn definition(root: &RunId, owner: &RunId, body: &mut Value) {
    let id = definition_id(body);
    body["definitionId"] = json!(id);
    body["definitionPosition"] = json!(run_position(
        root,
        owner,
        &crate::v2_run_ledger::initial_cursor()
    ));
    body["version"] = json!(2);
    body["projectionVersion"] = json!(2);
    position(root, owner, &mut body["cursor"]);
    position(root, owner, &mut body["history"]["cursor"]);
    position(root, owner, &mut body["history"]["initialCursor"]);
    state(root, owner, body);
    files(root, body.pointer_mut("/metadata/artifacts"));
    remove_private(body);
}

fn reference(root: &RunId, value: &mut Value) {
    let Some(fields) = value.as_object_mut() else {
        return;
    };
    // Private history serializes u64 identities as strings for lossless legacy reading.
    let mut native = Value::Object(fields.clone());
    for key in ["execution", "nodeInstance"] {
        if let Some(number) = native[key].as_str().and_then(|n| n.parse::<u64>().ok()) {
            native[key] = json!(number);
        }
    }
    native["publicRunId"] = json!(root);
    if let Ok(reference) = serde_json::from_value::<crate::native_v2_contract::ExecutionRef>(native)
        && let Ok(execution) = reference.public_execution()
    {
        fields.insert("execution".into(), json!(execution));
    }
    fields.remove("publicRunId");
    fields.remove("originRunId");
    fields.insert("runId".into(), json!(root));
}

fn files(root: &RunId, value: Option<&mut Value>) {
    if let Some(value) = value {
        if let Ok(mut files) =
            serde_json::from_value::<openengine_cluster_protocol::PublishedFiles>(value.clone())
        {
            crate::native_v2_files::publication::public_files(root, &mut files);
            *value = json!(files);
        }
    }
}

fn event(root: &RunId, owner: &RunId, record: &mut Value) {
    position(root, owner, &mut record["cursor"]);
    if let Some(fields) = record.as_object_mut() {
        fields.remove("partId");
        fields.remove("runCursor");
    }
    let event = &mut record["event"];
    match event["kind"].as_str() {
        Some("node_started" | "execution_voided" | "wait_deferred" | "request_deferred") => {
            reference(root, &mut event["reference"])
        }
        Some("node_completed") => reference(root, &mut event["completion"]["reference"]),
        Some("vector") => {
            event["vector"]["runId"] = json!(root);
            if event["vector"]["kind"] == "answer" && event["vector"].get("answeredBy").is_none() {
                event["vector"]["answeredBy"] =
                    json!(openengine_cluster_protocol::AnsweredBy::unknown());
            }
        }
        Some("final_artifacts_published") => files(root, event.get_mut("artifacts")),
        Some("terminal" | "primary_graph_completed") => {
            files(root, event.pointer_mut("/metadata/artifacts"));
            if let Some(value) = event.pointer_mut("/result/context") {
                context(root, owner, value);
            }
        }
        // Imported prerequisites are already represented by the surviving prefix. Keep the
        // position for reconnects without counting their executions or copied vectors again.
        Some("prior_execution") => {
            let prior = &event["execution"];
            let mut reference_value = json!({"runId":prior.get("origin_run_id").filter(|v| !v.is_null()).unwrap_or(&json!(owner)),"node":prior["occurrence"]["node"],"nodeInstance":prior["node_instance"],"execution":prior["execution"]});
            reference(root, &mut reference_value);
            let outcome = prior.pointer("/state/Settled/outcome").cloned();
            *event = json!({"kind":"execution_restored", "reference":reference_value, "active":prior["state"] == "Active"});
            if let Some(outcome) = outcome {
                event["outcome"] = outcome;
            }
        }
        _ => {}
    }
}

pub(super) fn page(root: &RunId, owner: &RunId, after: &Cursor, body: &mut Value) {
    body["version"] = json!(2);
    body["projectionVersion"] = json!(2);
    let current = body["currentPartId"]
        .as_str()
        .map(RunId::new)
        .unwrap_or_else(|| owner.clone());
    body["headDefinitionPosition"] = json!(run_position(
        root,
        &current,
        &crate::v2_run_ledger::initial_cursor()
    ));
    body["definitionPosition"] = json!(run_position(
        root,
        owner,
        &crate::v2_run_ledger::initial_cursor()
    ));
    if let Some(imports) = body.get_mut("imports").and_then(Value::as_array_mut) {
        let imports = std::mem::take(imports);
        if let Some(events) = body.get_mut("events").and_then(Value::as_array_mut) {
            events.extend(imports);
            events.sort_by_key(|record| {
                record["cursor"]
                    .as_str()
                    .and_then(|s| crate::v2_run_ledger::cursor_sequence(&Cursor::new(s)).ok())
                    .unwrap_or(0)
            });
        }
    }
    if let Some(imported) = body
        .get_mut("importedControl")
        .and_then(Value::as_array_mut)
    {
        let imported = std::mem::take(imported);
        if let Some(control) = body.get_mut("control").and_then(Value::as_array_mut) {
            control.extend(imported);
            control.sort_by_key(|record| {
                record["cursor"]
                    .as_str()
                    .and_then(|s| crate::v2_run_ledger::cursor_sequence(&Cursor::new(s)).ok())
                    .unwrap_or(0)
            });
        }
    }
    body["afterCursor"] = json!(run_position(root, owner, after));
    for key in ["nextCursor", "headCursor"] {
        position(root, owner, &mut body[key]);
    }
    body["complete"] = json!(body["nextCursor"] == body["headCursor"]);
    state(root, owner, body);
    if let Some(events) = body.get_mut("events").and_then(Value::as_array_mut) {
        // Recovery ownership is storage bookkeeping. It is neither a logical execution nor a
        // public routing resource, even when it was originally written by the current owner.
        events.retain(|record| {
            record["event"]["kind"] != "vector"
                || record["event"]["vector"]["kind"] != "continuation"
        });
    }
    for key in ["events", "imports"] {
        if let Some(records) = body.get_mut(key).and_then(Value::as_array_mut) {
            for record in records {
                event(root, owner, record);
                record["definitionPosition"] = json!(run_position(
                    root,
                    owner,
                    &crate::v2_run_ledger::initial_cursor()
                ));
            }
        }
    }
    for key in ["control", "importedControl"] {
        if let Some(records) = body.get_mut(key).and_then(Value::as_array_mut) {
            for record in records {
                position(root, owner, &mut record["cursor"]);
                // Preserve the reducer's enclosing iteration path before making its visit ID
                // opaque. Older/incomplete records can omit it without inventing a round.
                let iterations = record["visitId"]
                    .as_str()
                    .and_then(|visit| {
                        serde_json::from_str::<(String, Vec<u64>, Vec<u64>)>(visit).ok()
                    })
                    .filter(|(node, indices, iterations)| {
                        record["node"] == node.as_str()
                            && record["mapIndices"] == json!(indices)
                            && iterations.iter().all(|iteration| *iteration > 0)
                    })
                    .map(|(_, _, iterations)| iterations);
                if let Some(iterations) = iterations {
                    record["loopIterations"] = json!(iterations);
                }
                if let Some(visit) = record["visitId"].as_str() {
                    record["visitId"] = json!(format!(
                        "c5-{:x}",
                        Sha256::digest(json!([root, owner, visit]).to_string().as_bytes())
                    ));
                }
                if let Some(fields) = record.as_object_mut() {
                    fields.remove("partId");
                    fields.remove("runCursor");
                }
            }
        }
    }
    // Copied vector prerequisites are omitted; their positions cannot carry control events.
    let event_positions = body["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|record| record["cursor"].as_str().map(str::to_owned))
        .collect::<std::collections::HashSet<_>>();
    if let Some(controls) = body.get_mut("control").and_then(Value::as_array_mut) {
        controls.retain(|record| {
            record["cursor"]
                .as_str()
                .is_some_and(|cursor| event_positions.contains(cursor))
        });
    }
    // The private projector uses imports to connect checkpoints. The public chronological
    // reader already has those exact surviving events and must never replay them as new work.
    if let Some(fields) = body.as_object_mut() {
        fields.remove("imports");
        fields.remove("importedControl");
        fields.remove("omittedCursors");
    }
    remove_private(body);
}

fn remove_private(body: &mut Value) {
    if let Some(fields) = body.as_object_mut() {
        for key in [
            "partId",
            "currentPartId",
            "partCount",
            "parts",
            "ledgerRanges",
            "partAfterCursor",
            "partHeadCursor",
            "partNextCursor",
            "requestedRunId",
            "partView",
        ] {
            fields.remove(key);
        }
    }
}

pub(super) fn summary(root: &RunId, owner: &RunId, value: &mut Value) {
    position(root, owner, &mut value["cursor"]);
    state(root, owner, value);
    remove_private(value);
}
