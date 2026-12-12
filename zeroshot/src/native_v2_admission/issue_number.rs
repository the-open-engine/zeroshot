//! Whether caller-supplied `issueNumber` values of Git delivery nodes name issue URLs.
use openengine_cluster_protocol::{DataSelector, GraphNode, GraphSpec, PayloadType};
use serde_json::Value;

use crate::issue_tracker::{IssueField, parse_issue_field};
use crate::native_v2_delivery::DeliveryMode;

/// Every caller-supplied value bound to a delivery node's `issueNumber`.
/// A profile body sees the caller input projected to the profile's fields, and a profile the host
/// expands later may deliver the caller's own `issueNumber`. Maps cannot hold deliveries.
fn caller_values(node: &GraphNode, input: &Value, values: &mut Vec<String>) {
    match node {
        GraphNode::Verifier(verifier) if DeliveryMode::from_worker(&verifier.worker).is_some() => {
            let path = verifier.input_bindings.iter().find_map(|binding| {
                let [field] = binding.target.segments() else {
                    return None;
                };
                match &binding.value {
                    DataSelector::State { path } if field.as_str() == "issueNumber" => Some(path),
                    _ => None,
                }
            });
            let value = path.and_then(|path| {
                path.segments()
                    .iter()
                    .try_fold(input, |value, segment| value.get(segment.as_str()))
            });
            if let Some(value) = value.and_then(Value::as_str) {
                values.push(value.to_owned());
            }
        }
        GraphNode::Profile(profile) => match &profile.body {
            Some(body) => caller_values(
                body,
                &projected(profile.initial_input.as_ref(), input),
                values,
            ),
            None => {
                if let Some(value) = input.get("issueNumber").and_then(Value::as_str) {
                    values.push(value.to_owned());
                }
            }
        },
        GraphNode::Map(_) => {}
        _ => {
            for child in openengine_cluster_server::graph_verifier::graph_node_children(node) {
                caller_values(child, input, values);
            }
        }
    }
}

pub(super) fn projected(schema: Option<&PayloadType>, input: &Value) -> Value {
    match (schema, input) {
        (Some(PayloadType::Null), _) => Value::Null,
        (Some(PayloadType::Record { fields }), Value::Object(object)) => Value::Object(
            fields
                .iter()
                .filter_map(|(name, field)| {
                    object
                        .get(name.as_str())
                        .map(|value| (name.to_string(), projected(Some(&field.value_type), value)))
                })
                .collect(),
        ),
        (Some(PayloadType::Array { items }), Value::Array(values)) => Value::Array(
            values
                .iter()
                .map(|value| projected(Some(items), value))
                .collect(),
        ),
        _ => input.clone(),
    }
}

/// Whether a delivery node receives an issue URL from the caller as `issueNumber`: targets link
/// those only when they advertise `openengine.issue-references/v1`. This helper negotiates the
/// capability; admission and delivery separately validate metadata semantics.
#[must_use]
pub fn carries_issue_url(graph: &GraphSpec, input: &Value) -> bool {
    let mut values = Vec::new();
    caller_values(&graph.root, input, &mut values);
    values.iter().any(|value| is_issue_url(value))
}

/// Whether caller input for a graph the target stores (a saved profile or a stack) passes an
/// issue URL as `issueNumber`; the client cannot see where that graph delivers it.
#[must_use]
pub fn input_names_issue_url(input: &Value) -> bool {
    input
        .get("issueNumber")
        .and_then(Value::as_str)
        .is_some_and(is_issue_url)
}

fn is_issue_url(value: &str) -> bool {
    matches!(parse_issue_field(value), Ok(Some(IssueField::Url(_))))
}

#[cfg(test)]
#[path = "issue_number/tests.rs"]
mod tests;
