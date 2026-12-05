//! Caller-visible saved-profile completion schemas and authoring drafts.
use super::{data, WorkspaceError};
use openengine_cluster_protocol::{GraphSpec, PayloadType};
use serde_json::Value;

/// Apply data authoring with host-resolved profile bodies. Only authored references are returned.
/// The host must resolve the request from its authorized immutable catalog, never client expansions.
pub fn data_with_resolved_profiles(
    mut request: Value,
    resolved: &GraphSpec,
) -> Result<Value, WorkspaceError> {
    let mut bodies = std::collections::BTreeMap::new();
    collect_profile_nodes(&resolved.root, &mut bodies);
    insert_profile_bodies(&mut request["graph"]["root"], &bodies)?;
    let mut result = super::data(request)?;
    strip_profile_bodies(&mut result["graph"]["root"]);
    Ok(result)
}

/// Selectable paths and complete types for caller-visible profiles; no child state or controls.
pub fn profile_outputs(graph: &GraphSpec) -> Result<Value, WorkspaceError> {
    let mut profiles = std::collections::BTreeMap::new();
    collect_profile_nodes(&graph.root, &mut profiles);
    let results = profiles
        .into_iter()
        .map(|(name, profile)| {
            (
                name,
                profile
                    .body
                    .as_deref()
                    .map(profile_result_fields)
                    .unwrap_or_default(),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    serde_json::to_value(results).map_err(|error| WorkspaceError::internal(error.to_string()))
}

fn collect_profile_nodes<'a>(
    node: &'a openengine_cluster_protocol::GraphNode,
    profiles: &mut std::collections::BTreeMap<String, &'a openengine_cluster_protocol::ProfileNode>,
) {
    if let openengine_cluster_protocol::GraphNode::Profile(profile) = node {
        profiles.insert(profile.name.to_string(), profile);
    } else {
        for child in openengine_cluster_server::graph_verifier::graph_node_children(node) {
            collect_profile_nodes(child, profiles);
        }
    }
}

#[derive(serde::Serialize)]
pub(super) struct ProfileResultField {
    pub path: Vec<String>,
    #[serde(rename = "type")]
    pub value_type: PayloadType,
}

/// Every independently selectable path, with its complete value type across own completions.
pub(super) fn profile_result_fields(
    body: &openengine_cluster_protocol::GraphNode,
) -> Vec<ProfileResultField> {
    let outputs = openengine_cluster_server::graph_verifier::profile_completion_outputs(body);
    let mut fields = Vec::new();
    collect_result_fields(&outputs, &mut Vec::new(), &mut fields);
    fields
}

fn collect_result_fields(
    outputs: &[&PayloadType],
    path: &mut Vec<String>,
    result: &mut Vec<ProfileResultField>,
) {
    if !path.is_empty()
        && let Some(value_type) = common_value_type(outputs)
    {
        result.push(ProfileResultField {
            path: path.clone(),
            value_type,
        });
    }
    let Some(PayloadType::Record { fields }) = outputs.first().copied() else {
        return;
    };
    for name in fields.keys() {
        let alternatives = outputs
            .iter()
            .map(|output| match output {
                PayloadType::Record { fields } => fields
                    .get(name)
                    .filter(|field| field.required)
                    .map(|field| &field.value_type),
                _ => None,
            })
            .collect::<Option<Vec<_>>>();
        if let Some(types) = alternatives {
            path.push(name.to_string());
            collect_result_fields(&types, path, result);
            path.pop();
        }
    }
}

fn common_value_type(outputs: &[&PayloadType]) -> Option<PayloadType> {
    match *outputs.first()? {
        PayloadType::Record { .. } => {
            let records = outputs
                .iter()
                .map(|output| match output {
                    PayloadType::Record { fields } => Some(fields),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            let names = records
                .iter()
                .flat_map(|fields| fields.keys())
                .collect::<std::collections::BTreeSet<_>>();
            let mut fields = std::collections::BTreeMap::new();
            for name in names {
                let alternatives = records
                    .iter()
                    .filter_map(|fields| fields.get(name))
                    .collect::<Vec<_>>();
                let required = alternatives.len() == records.len()
                    && alternatives.iter().all(|field| field.required);
                let types = alternatives
                    .iter()
                    .map(|field| &field.value_type)
                    .collect::<Vec<_>>();
                fields.insert(
                    name.clone(),
                    openengine_cluster_protocol::RecordField {
                        value_type: common_value_type(&types)?,
                        required,
                    },
                );
            }
            Some(PayloadType::Record { fields })
        }
        PayloadType::Enum { .. } => {
            let mut labels = std::collections::BTreeSet::new();
            for output in outputs {
                let PayloadType::Enum { values } = output else {
                    return None;
                };
                labels.extend(values.values().iter().cloned());
            }
            Some(PayloadType::Enum {
                values: openengine_cluster_protocol::NonEmptyEnumSet::new(
                    labels.into_iter().collect(),
                )
                .ok()?,
            })
        }
        PayloadType::Array { .. } => {
            let items = outputs
                .iter()
                .map(|output| match output {
                    PayloadType::Array { items } => Some(items.as_ref()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            Some(PayloadType::Array {
                items: Box::new(common_value_type(&items)?),
            })
        }
        _ => outputs
            .iter()
            .find(|candidate| outputs.iter().all(|output| output.is_subtype_of(candidate)))
            .map(|widest| (*widest).clone()),
    }
}

fn insert_profile_bodies(
    node: &mut Value,
    profiles: &std::collections::BTreeMap<String, &openengine_cluster_protocol::ProfileNode>,
) -> Result<(), WorkspaceError> {
    if node["kind"] == "profile" {
        if node.get("body").is_some() || node.get("initialInput").is_some() {
            return Err(WorkspaceError::invalid(
                "Profile references must omit their expansion.".into(),
            ));
        }
        let profile = node["name"]
            .as_str()
            .and_then(|name| profiles.get(name))
            .ok_or_else(|| WorkspaceError::invalid("Profile result is unavailable.".into()))?;
        node["body"] = serde_json::to_value(&profile.body)
            .map_err(|error| WorkspaceError::internal(error.to_string()))?;
        node["initialInput"] = serde_json::to_value(&profile.initial_input)
            .map_err(|error| WorkspaceError::internal(error.to_string()))?;
    } else {
        visit_children_mut(node, |child| insert_profile_bodies(child, profiles))?;
    }
    Ok(())
}

fn strip_profile_bodies(node: &mut Value) {
    if node["kind"] == "profile" {
        if let Some(node) = node.as_object_mut() {
            node.remove("body");
            node.remove("initialInput");
        }
    } else {
        let _ = visit_children_mut(node, |child| {
            strip_profile_bodies(child);
            Ok(())
        });
    }
}

fn visit_children_mut(
    node: &mut Value,
    mut visit: impl FnMut(&mut Value) -> Result<(), WorkspaceError>,
) -> Result<(), WorkspaceError> {
    let paths = data::child_values(node)
        .into_iter()
        .map(|(path, _)| path)
        .collect::<Vec<_>>();
    for path in paths {
        if let Some(child) = node.pointer_mut(&path) {
            visit(child)?;
        }
    }
    Ok(())
}
