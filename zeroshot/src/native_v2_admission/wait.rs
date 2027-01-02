use openengine_cluster_protocol::{GraphNode, NodeRuntimeBinding, PayloadType};
use super::{NativeV2AdmissionError, validation::ExecutableDeclaration};
use crate::native_v2_wait;

pub(super) fn validate_timeouts(node: &GraphNode) -> Result<(), NativeV2AdmissionError> {
    if let GraphNode::Verifier(v) = node {
        crate::native_v2_request::launch::validate_declaration(v).map_err(|detail| {
            NativeV2AdmissionError::InvalidRuntimeBinding {
                node: v.name.clone(),
                detail,
            }
        })?;
    }
    if let GraphNode::Verifier(inbox) = node
        && inbox.worker.as_str() == crate::native_v2_request::inbox::INBOX_WORKER_REF
        && !inbox.artifacts.is_empty()
    {
        return Err(NativeV2AdmissionError::InvalidRuntimeBinding {
            node: inbox.name.clone(),
            detail: "inbox waits forbid artifacts".to_owned(),
        });
    }
    if let GraphNode::Verifier(wait) = node
        && [
            native_v2_wait::WAIT_WORKER_REF,
            crate::native_v2_request::ASK_WORKER_REF,
            crate::native_v2_request::inbox::INBOX_WORKER_REF,
        ]
        .contains(&wait.worker.as_str())
        && ((wait.worker.as_str() == native_v2_wait::WAIT_WORKER_REF && wait.timeout_ms.is_some())
            || wait.timeout_ms.is_some_and(|timeout| {
                timeout.get() > crate::native_v2_request::MAX_DEADLINE_MILLIS
            }))
    {
        return Err(NativeV2AdmissionError::InvalidRuntimeBinding {
            node: wait.name.clone(),
            detail: "wait forbids timeoutMs; ask and inbox permit at most 30 days".to_owned(),
        });
    }
    for child in openengine_cluster_server::graph_verifier::graph_node_children(node) {
        validate_timeouts(child)?;
    }
    Ok(())
}

pub(super) fn validate_binding(
    node: &ExecutableDeclaration,
    binding: &NodeRuntimeBinding,
) -> Result<(), NativeV2AdmissionError> {
    if openengine_cluster_protocol::RunRelationship::from_worker(node.worker.as_str()).is_some() {
        return if node.contract.verifier.is_some()
            && matches!(binding, NodeRuntimeBinding::Request {})
        {
            Ok(())
        } else {
            Err(NativeV2AdmissionError::InvalidRuntimeBinding {
                node: node.name.clone(),
                detail: "run launches require a verifier with the request binding".to_owned(),
            })
        };
    }
    let wait = node.worker.as_str() == native_v2_wait::WAIT_WORKER_REF;
    let ask = node.worker.as_str() == crate::native_v2_request::ASK_WORKER_REF;
    let inbox = node.worker.as_str() == crate::native_v2_request::inbox::INBOX_WORKER_REF;
    if !wait && !ask && !inbox && !matches!(binding, NodeRuntimeBinding::Request {}) {
        return Ok(());
    }
    let valid = (wait || ask || inbox)
        && matches!(binding, NodeRuntimeBinding::Request {})
        && node.instructions.is_none()
        && node.attempts == 1
        && (if inbox {
            crate::native_v2_request::inbox::input_schema()
                .ok()
                .as_ref()
                == Some(&node.contract.input)
        } else if ask {
            crate::native_v2_request::valid_input(&node.contract.input)
        } else {
            native_v2_wait::input_schema().ok().as_ref() == Some(&node.contract.input)
        })
        && (if inbox {
            crate::native_v2_request::inbox::output_schema()
                .ok()
                .as_ref()
                == Some(&node.contract.output)
        } else if ask {
            crate::native_v2_request::valid_output(&node.contract.output)
        } else {
            node.contract.output == PayloadType::Null
        })
        && node.contract.verifier.as_ref().is_some_and(|contract| {
            (ask || (if inbox {
                crate::native_v2_request::inbox::signal_labels()
            } else {
                native_v2_wait::signal_labels()
            })
            .ok()
            .as_ref()
                == Some(&contract.signals))
                && native_v2_wait::diagnostic_schema().ok().as_ref() == Some(&contract.diagnostic)
        });
    if valid {
        Ok(())
    } else {
        Err(NativeV2AdmissionError::InvalidRuntimeBinding {
        node: node.name.clone(), detail: "request requires a valid wait, ask or inbox verifier contract, no instructions, and attempts: 1".to_owned(),
    })
    }
}
