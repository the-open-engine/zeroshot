use openengine_cluster_protocol::{NodeRuntimeBinding, RuntimePlan, ResolvedSource};
use super::{NativeV2AdmissionError, validation::ExecutableDeclaration};
use crate::native_v2_issue_delivery::{
    ISSUE_DELIVERY_WORKER_REF, issue_input_schema, issue_result_schema,
};
fn invalid(message: impl Into<String>) -> NativeV2AdmissionError {
    NativeV2AdmissionError::InvalidRuntime(message.into())
}
pub(super) fn validate_declaration(
    node: &ExecutableDeclaration,
    binding: &NodeRuntimeBinding,
) -> Result<(), NativeV2AdmissionError> {
    let NodeRuntimeBinding::IssueDelivery { max_issues, .. } = binding else {
        return Err(invalid("issue worker requires issue_delivery binding"));
    };
    if !(1..=1000).contains(max_issues) {
        return Err(invalid("maxIssues must be 1..=1000"));
    }
    if node.worker.as_str() != ISSUE_DELIVERY_WORKER_REF
        || node.instructions.is_some()
        || !valid_input_schema(&node.contract.input)
        || issue_result_schema().ok().as_ref() != Some(&node.contract.output)
        || !node.contract.verifier.as_ref().is_some_and(|v| {
            v.signals.is_empty() && v.diagnostic == openengine_cluster_protocol::PayloadType::Null
        })
    {
        return Err(invalid(format!(
            "invalid issue delivery contract on {}",
            node.name.as_str()
        )));
    }
    Ok(())
}
pub(super) fn validate_destinations(
    runtime: &RuntimePlan,
    source: Option<&ResolvedSource>,
) -> Result<(), NativeV2AdmissionError> {
    for binding in runtime.nodes().values() {
        if let NodeRuntimeBinding::IssueDelivery { destinations, .. } = binding {
            if crate::native_v2_issue_delivery::access::named(binding)
                .map_err(|e| invalid(e.to_string()))?
            {
                let urls = destinations.as_ref().ok_or_else(|| {
                    invalid("named issue connections require explicit destinations")
                })?;
                for url in urls {
                    crate::native_v2_issue_delivery::access::validate_url(url)
                        .map_err(|e| invalid(e.to_string()))?;
                }
                continue;
            }
            let forge = source
                .and_then(crate::source_code_provider::adapters::core::source_forge)
                .ok_or_else(|| invalid("issue delivery requires a source forge"))?;
            crate::native_v2_issue_delivery::allowed_destinations(&forge, destinations.as_deref())
                .map_err(|e| invalid(e.to_string()))?;
        }
    }
    Ok(())
}

// A narrower authored input may omit unused optional keys or declare them null. Strict provider
// output lanes already normalize optional nulls; caller input remains unchanged.
fn valid_input_schema(input: &openengine_cluster_protocol::PayloadType) -> bool {
    use openengine_cluster_protocol::PayloadType;
    let Ok(canonical) = issue_input_schema() else {
        return false;
    };
    fn compatible(actual: &PayloadType, expected: &PayloadType) -> bool {
        match (actual, expected) {
            (PayloadType::Record { fields: a }, PayloadType::Record { fields: e }) => {
                e.iter()
                    .all(|(name, field)| !field.required || a.get(name).is_some_and(|a| a.required))
                    && a.iter().all(|(name, field)| {
                        e.get(name).is_some_and(|e| {
                            (!e.required && field.value_type == PayloadType::Null)
                                || compatible(&field.value_type, &e.value_type)
                        })
                    })
            }
            (PayloadType::Array { items: a }, PayloadType::Array { items: e }) => compatible(a, e),
            _ => actual == expected,
        }
    }
    compatible(input, &canonical)
}
