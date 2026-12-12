//! Check concrete caller metadata without requiring future worker output.
use openengine_cluster_protocol::{DataSelector, GraphNode};
use serde_json::Value;

use super::NativeV2AdmissionError;
use crate::native_v2_delivery::{DeliveryMode, validate_delivery_input};

pub(super) fn validate_known_metadata(
    node: &GraphNode,
    input: &Value,
) -> Result<(), NativeV2AdmissionError> {
    match node {
        GraphNode::Verifier(verifier)
            if DeliveryMode::from_worker(&verifier.worker)
                .is_some_and(|mode| mode != DeliveryMode::Push) =>
        {
            let known = verifier
                .input_bindings
                .iter()
                .filter(|binding| {
                    let DataSelector::State { path } = &binding.value else {
                        return false;
                    };
                    path.segments()
                        .iter()
                        .try_fold(input, |value, segment| value.get(segment.as_str()))
                        .is_some()
                })
                .cloned()
                .collect::<Vec<_>>();
            // Use execution's binding rules so nested targets retain their actual JSON shape.
            let mut input =
                crate::full_v1_reducer::bind_payload(&known, input, None).map_err(|_| {
                    NativeV2AdmissionError::InvalidDeliveryInput {
                        node: verifier.name.clone(),
                        detail: "input: could not bind delivery metadata".to_owned(),
                    }
                })?;
            // A partial manifest can receive title/description from workers later. Supply only
            // valid placeholders for those required strings, then use the runtime parser's
            // exact rules for every known field. No known bindings is valid legacy null input.
            if known.len() != verifier.input_bindings.len()
                && let Value::Object(fields) = &mut input
            {
                for field in ["title", "description"] {
                    fields
                        .entry(field)
                        .or_insert_with(|| Value::String(String::new()));
                }
            }
            validate_delivery_input(&input).map_err(|detail| {
                NativeV2AdmissionError::InvalidDeliveryInput {
                    node: verifier.name.clone(),
                    detail,
                }
            })?;
        }
        GraphNode::Profile(profile) => {
            if let Some(body) = &profile.body {
                let input = super::issue_number::projected(profile.initial_input.as_ref(), input);
                validate_known_metadata(body, &input)?;
            }
        }
        _ => {
            for child in openengine_cluster_server::graph_verifier::graph_node_children(node) {
                validate_known_metadata(child, input)?;
            }
        }
    }
    Ok(())
}
