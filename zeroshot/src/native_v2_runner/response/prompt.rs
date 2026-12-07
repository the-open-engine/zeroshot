use std::{collections::BTreeMap, fmt};

use openengine_cluster_protocol::{
    EnumLabel, FieldName, NodeInstructions, NonEmptyEnumSet, PayloadType, WorkerOutcome,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{
    EnvelopeFault, FilepathContext, MAX_RESPONSE_ERROR_BYTES, NodeResponseContract,
    NodeResponseError, NodeRunnerError, ProviderSchemaDialect, ResponseDelivery, guidance, review,
    OPENAI_OPTIONAL_NULL_OMISSION,
};

pub(super) const EXPECTED_SHAPE_HEADER: &str = "Expected shape (angle-bracket placeholders are not JSON; \
     replace each with a real value; \"name\"? marks an optional field; the schema or contract above \
     stays authoritative):";
pub(super) const STRICT_EXPECTED_SHAPE_HEADER: &str = "Expected shape (angle-bracket placeholders are not JSON; \
     replace each with a real value; every field must be present, and \"X or Y\" means write Y \
     when the optional field has no value; the schema above stays authoritative):";
pub(super) const START_REPLY_SENTENCE: &str = "Start the reply with the opening brace and end it with the final \
     closing brace of that one object.";

/// One-line skeleton of the expected provider response. Angle-bracket placeholders are not JSON,
/// so copying the skeleton verbatim can never pass validation. The strict dialect writes every
/// optional field with its omission value instead of a `?` marker, matching the strict schema.
pub(super) fn response_skeleton(
    contract: &NodeResponseContract,
    dialect: ProviderSchemaDialect,
) -> Result<String, NodeRunnerError> {
    let mut out = String::from("{\"response\":");
    match contract {
        NodeResponseContract::Worker { output } => payload_skeleton(output, dialect, &mut out)?,
        NodeResponseContract::Verifier {
            output,
            signals,
            diagnostic,
        } => {
            out.push_str("{\"output\":");
            payload_skeleton(output, dialect, &mut out)?;
            out.push_str(",\"signals\":{");
            for (index, (name, labels)) in signals.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&json_string(name.as_str())?);
                out.push_str(":<one of ");
                for (label_index, label) in labels.values().iter().enumerate() {
                    if label_index > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&json_string(label.as_str())?);
                }
                out.push('>');
            }
            out.push_str("},\"diagnostic\":");
            payload_skeleton(diagnostic, dialect, &mut out)?;
            out.push('}');
        }
    }
    out.push('}');
    Ok(out)
}

/// The correction-turn header matching the skeleton's dialect: the standard dialect marks
/// optional fields with `?`, while the strict dialect requires every field and names its
/// omission value.
pub(super) fn expected_shape_header(dialect: ProviderSchemaDialect) -> &'static str {
    match dialect {
        ProviderSchemaDialect::Standard => EXPECTED_SHAPE_HEADER,
        ProviderSchemaDialect::OpenAiStrict => STRICT_EXPECTED_SHAPE_HEADER,
    }
}

pub(super) fn payload_skeleton(
    payload: &PayloadType,
    dialect: ProviderSchemaDialect,
    out: &mut String,
) -> Result<(), NodeRunnerError> {
    match payload {
        PayloadType::Null => out.push_str("null"),
        PayloadType::Boolean => out.push_str("<boolean>"),
        PayloadType::Integer => out.push_str("<integer>"),
        PayloadType::Number => out.push_str("<number>"),
        PayloadType::String => out.push_str("<string>"),
        PayloadType::Filepath => out.push_str("<existing workspace file or folder path>"),
        PayloadType::Record { fields } => {
            out.push('{');
            for (index, (name, field)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&json_string(name.as_str())?);
                if !field.required && dialect == ProviderSchemaDialect::OpenAiStrict {
                    out.push(':');
                    if matches!(field.value_type, PayloadType::Null) {
                        out.push_str("null or ");
                        out.push_str(&json_string(OPENAI_OPTIONAL_NULL_OMISSION)?);
                    } else {
                        payload_skeleton(&field.value_type, dialect, out)?;
                        out.push_str(" or null");
                    }
                } else {
                    if !field.required {
                        out.push('?');
                    }
                    out.push(':');
                    payload_skeleton(&field.value_type, dialect, out)?;
                }
            }
            out.push('}');
        }
        PayloadType::Array { items } => {
            out.push('[');
            payload_skeleton(items, dialect, out)?;
            out.push_str(",...]");
        }
        PayloadType::Enum { values } => {
            out.push_str("<one of ");
            for (index, label) in values.values().iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(&json_string(label.as_str())?);
            }
            out.push('>');
        }
    }
    Ok(())
}

pub(super) fn json_string(value: &str) -> Result<String, NodeRunnerError> {
    serde_json::to_string(value).map_err(|_| NodeRunnerError::Driver)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProviderResponseEnvelope {
    pub(super) response: Value,
}

impl fmt::Display for NodeResponseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.message.len() <= MAX_RESPONSE_ERROR_BYTES {
            return formatter.write_str(&self.message);
        }
        let mut end = MAX_RESPONSE_ERROR_BYTES.saturating_sub(3);
        while !self.message.is_char_boundary(end) {
            end -= 1;
        }
        formatter.write_str(&self.message[..end])?;
        formatter.write_str("...")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VerifierResponse {
    pub(super) output: Value,
    pub(super) signals: BTreeMap<FieldName, EnumLabel>,
    pub(super) diagnostic: Value,
}

/// The runtime may add a `truncated` signal to review verifiers without making every ordinary
/// verdict carry it. A missing signal is false; a present one still has to use a declared label.
pub(super) fn is_optional_signal(name: &FieldName, bounded_review: bool) -> bool {
    bounded_review && name.as_str() == review::TRUNCATED_FIELD
}

pub(super) fn validate_signals(
    expected: &BTreeMap<FieldName, NonEmptyEnumSet>,
    actual: &BTreeMap<FieldName, EnumLabel>,
    bounded_review: bool,
) -> Result<(), NodeResponseError> {
    for name in expected.keys() {
        if !actual.contains_key(name) && !is_optional_signal(name, bounded_review) {
            return Err(NodeResponseError::new(format!(
                "signals is missing required field {}",
                name.as_str()
            )));
        }
    }
    for (name, label) in actual {
        let Some(labels) = expected.get(name) else {
            return Err(NodeResponseError::new(format!(
                "signals contains undeclared field {}",
                name.as_str()
            )));
        };
        if !labels.values().iter().any(|allowed| allowed == label) {
            return Err(NodeResponseError::new(format!(
                "signals.{} contains undeclared label {}",
                name.as_str(),
                label.as_str()
            )));
        }
    }
    Ok(())
}

pub(super) fn validate_native_v2_outcome(outcome: &WorkerOutcome) -> Result<(), NodeRunnerError> {
    outcome.validate().map_err(|_| NodeRunnerError::Driver)?;
    match outcome {
        WorkerOutcome::Verified { artifacts, .. } | WorkerOutcome::Verifier { artifacts, .. }
            if !artifacts.is_empty() =>
        {
            Err(NodeRunnerError::Driver)
        }
        WorkerOutcome::Verified { .. }
        | WorkerOutcome::Verifier { .. }
        | WorkerOutcome::Error { .. } => Ok(()),
    }
}

pub(super) fn payload_schema(payload: &PayloadType, dialect: ProviderSchemaDialect) -> Value {
    match payload {
        PayloadType::Null => json!({ "type": "null" }),
        PayloadType::Boolean => json!({ "type": "boolean" }),
        PayloadType::Integer => json!({ "type": "integer" }),
        PayloadType::Number => json!({ "type": "number" }),
        PayloadType::String => json!({ "type": "string" }),
        PayloadType::Filepath => {
            json!({ "type": "string", "minLength": 1, "description": "Path to an existing file or folder in the working workspace. This validates the path and does not publish it." })
        }
        PayloadType::Record { fields } => {
            let properties = fields
                .iter()
                .map(|(name, field)| {
                    let schema = payload_schema(&field.value_type, dialect);
                    let schema =
                        if !field.required && dialect == ProviderSchemaDialect::OpenAiStrict {
                            openai_optional_schema(&field.value_type, schema)
                        } else {
                            schema
                        };
                    (name.as_str().to_owned(), schema)
                })
                .collect::<BTreeMap<_, _>>();
            let required = fields
                .iter()
                .filter(|(_, field)| {
                    field.required || dialect == ProviderSchemaDialect::OpenAiStrict
                })
                .map(|(name, _)| name.as_str().to_owned())
                .collect();
            closed_object_schema(properties, required)
        }
        PayloadType::Array { items } => {
            json!({ "type": "array", "items": payload_schema(items, dialect) })
        }
        PayloadType::Enum { values } => enum_schema(values.values().iter().map(EnumLabel::as_str)),
    }
}

pub(super) fn validate_paths(
    schema: &PayloadType,
    value: &Value,
    workspace: FilepathContext<'_>,
    field: &str,
) -> Result<(), NodeResponseError> {
    match schema {
        PayloadType::Filepath => {
            let path = value
                .as_str()
                .ok_or_else(|| NodeResponseError::new(format!("{field} requires a filepath")))?;
            workspace.resolve(path).map(|_| ()).map_err(|error| {
                NodeResponseError::new(format!("{field} filepath {path:?}: {error}"))
            })
        }
        PayloadType::Record { fields } => {
            for (name, schema) in fields {
                if let Some(value) = value.get(name.as_str()) {
                    validate_paths(
                        &schema.value_type,
                        value,
                        workspace,
                        &format!("{field}.{}", name.as_str()),
                    )?;
                }
            }
            Ok(())
        }
        PayloadType::Array { items } => {
            for (index, value) in value.as_array().into_iter().flatten().enumerate() {
                validate_paths(items, value, workspace, &format!("{field}[{index}]"))?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(super) fn openai_optional_schema(payload: &PayloadType, schema: Value) -> Value {
    let omission = match payload {
        PayloadType::Null => json!({
            "type": "string",
            "enum": [OPENAI_OPTIONAL_NULL_OMISSION],
            "description": "Use this sentinel when the optional field is omitted."
        }),
        _ => json!({ "type": "null" }),
    };
    json!({ "anyOf": [schema, omission] })
}

pub(super) fn openai_value_is_omitted(payload: &PayloadType, value: Option<&Value>) -> bool {
    match payload {
        PayloadType::Null => value.and_then(Value::as_str) == Some(OPENAI_OPTIONAL_NULL_OMISSION),
        _ => value.is_some_and(Value::is_null),
    }
}

pub(super) fn normalize_openai_payload(payload: &PayloadType, value: &mut Value) {
    match (payload, value) {
        (PayloadType::Record { fields }, Value::Object(values)) => {
            for (name, field) in fields {
                let name = name.as_str();
                if !field.required && openai_value_is_omitted(&field.value_type, values.get(name)) {
                    values.remove(name);
                    continue;
                }
                if let Some(field_value) = values.get_mut(name) {
                    normalize_openai_payload(&field.value_type, field_value);
                }
            }
        }
        (PayloadType::Array { items }, Value::Array(values)) => {
            for item in values {
                normalize_openai_payload(items, item);
            }
        }
        _ => {}
    }
}

pub(super) fn enum_schema<'a>(values: impl Iterator<Item = &'a str>) -> Value {
    json!({ "type": "string", "enum": values.collect::<Vec<_>>() })
}

pub(super) fn closed_object_schema(
    properties: BTreeMap<String, Value>,
    required: Vec<String>,
) -> Value {
    let properties = properties.into_iter().collect::<Map<_, _>>();
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

pub(super) fn review_guidance(response: &NodeResponseContract, declared: Option<u32>) -> String {
    match response {
        NodeResponseContract::Verifier { diagnostic, .. }
            if review::payload_has_criteria(diagnostic) =>
        {
            review::guidance(diagnostic, declared)
        }
        NodeResponseContract::Worker { .. } | NodeResponseContract::Verifier { .. } => {
            String::new()
        }
    }
}

/// Renders one provider-neutral message-delivery turn for a graph node.
pub fn render_agent_prompt(
    instructions: &NodeInstructions,
    input: &Value,
    response: &NodeResponseContract,
) -> Result<String, NodeRunnerError> {
    render_agent_prompt_with_delivery(AgentMessagePromptRequest {
        instructions,
        input,
        response,
        delivery: ResponseDelivery::Message,
        max_output_tokens: None,
    })
}

pub(crate) struct AgentMessagePromptRequest<'a> {
    pub(crate) instructions: &'a NodeInstructions,
    pub(crate) input: &'a Value,
    pub(crate) response: &'a NodeResponseContract,
    pub(crate) delivery: ResponseDelivery,
    pub(crate) max_output_tokens: Option<u32>,
}

pub(crate) fn render_agent_prompt_with_delivery(
    request: AgentMessagePromptRequest<'_>,
) -> Result<String, NodeRunnerError> {
    let AgentMessagePromptRequest {
        instructions,
        input,
        response,
        delivery,
        max_output_tokens,
    } = request;
    let runtime_guidance = guidance::runtime_guidance(response);
    let bounded_review = response.is_bounded_review();
    let bounded = review::bound_input(input, bounded_review);
    let review_guidance = format!(
        "{}{}",
        review_guidance(response, max_output_tokens),
        if bounded_review {
            review::input_guidance(bounded.summarized)
        } else {
            ""
        }
    );
    let instructions = instructions.as_str();
    let input = serde_json::to_string(&bounded.value).map_err(|_| NodeRunnerError::Driver)?;
    let response = serde_json::to_string(response).map_err(|_| NodeRunnerError::Driver)?;
    let delivery = delivery.instruction();
    Ok(format!(
        "Execute this graph node using the shared workspace.\n\
         Authored instructions:\n{instructions}\n\
         {runtime_guidance}{review_guidance}\
         Input JSON:\n{input}\n\
         Runtime-owned response contract:\n{response}\n\
         The response contract describes the required type; never return the contract itself. \
         {delivery}The provider response must be exactly \
         an object with one field named response. For a worker, response contains the output \
         value; an output contract of {{\"kind\":\"null\"}} requires the literal null inside \
         {{\"response\":null}}. For a verifier, response contains exactly an object with output, \
         signals, and diagnostic; every signal must use one of its declared labels."
    ))
}

/// Renders a provider-neutral node turn with the provider's machine-readable response schema in
/// place of the ephemeral contract object.
///
/// Lanes that have no native schema flag, such as Pi, carry the schema in the prompt itself. The
/// contract object is deliberately omitted because its `kind` discriminator is runtime bookkeeping
/// that providers otherwise copy into their final response.
#[cfg(test)]
pub(crate) fn render_agent_prompt_with_schema(
    instructions: &NodeInstructions,
    input: &Value,
    response: &NodeResponseContract,
    dialect: ProviderSchemaDialect,
) -> Result<String, NodeRunnerError> {
    render_agent_prompt_with_schema_and_budget(AgentPromptRequest {
        instructions,
        input,
        response,
        dialect,
        max_output_tokens: None,
    })
}

/// Everything a schema prompt needs, including the lane's applied output limit.
pub(crate) struct AgentPromptRequest<'a> {
    pub(crate) instructions: &'a NodeInstructions,
    pub(crate) input: &'a Value,
    pub(crate) response: &'a NodeResponseContract,
    pub(crate) dialect: ProviderSchemaDialect,
    pub(crate) max_output_tokens: Option<u32>,
}

/// Budget-aware variant for lanes that apply a caller-declared output limit.
pub(crate) fn render_agent_prompt_with_schema_and_budget(
    request: AgentPromptRequest<'_>,
) -> Result<String, NodeRunnerError> {
    let AgentPromptRequest {
        instructions,
        input,
        response,
        dialect,
        max_output_tokens,
    } = request;
    let runtime_guidance = guidance::runtime_guidance(response);
    let bounded_review = response.is_bounded_review();
    let bounded = review::bound_input(input, bounded_review);
    let review_guidance = format!(
        "{}{}",
        review_guidance(response, max_output_tokens),
        if bounded_review {
            review::input_guidance(bounded.summarized)
        } else {
            ""
        }
    );
    let instructions = instructions.as_str();
    let input = serde_json::to_string(&bounded.value).map_err(|_| NodeRunnerError::Driver)?;
    let response_schema = serde_json::to_string(&response.provider_schema(dialect))
        .map_err(|_| NodeRunnerError::Driver)?;
    Ok(format!(
        "Execute this graph node using the shared workspace.\n\
         Authored instructions:\n{instructions}\n\
         {runtime_guidance}{review_guidance}\
         Input JSON:\n{input}\n\
         Runtime-owned response schema:\n{response_schema}\n\
         The response schema describes the required JSON value; never return the schema itself. \
         Return only JSON with no Markdown or commentary. The provider response must be exactly \
         an object with one field named response whose value matches the schema's response \
         property. For a worker, response contains the output value; a response property whose \
         type is null requires the literal null inside {{\"response\":null}}. For a verifier, \
         response contains exactly an object with output, signals, and diagnostic; every signal \
         must use one of its declared labels."
    ))
}

/// Renders one mechanical correction turn in the already-open provider session.
pub(crate) fn render_agent_correction(
    response: &NodeResponseContract,
    error: &NodeResponseError,
    fault: Option<EnvelopeFault>,
    delivery: ResponseDelivery,
) -> Result<String, NodeRunnerError> {
    if delivery == ResponseDelivery::StructuredOutput {
        let response = serde_json::to_string(response).map_err(|_| NodeRunnerError::Driver)?;
        let delivery = delivery.instruction();
        return Ok(format!(
            "Your previous final response was rejected mechanically and was not passed to the graph.\n\
             Validation error:\n{error}\n\
             Response contract:\n{response}\n\
             {delivery}The provider response must be exactly an object with one field named \
             response whose value satisfies the response contract above."
        ));
    }
    let problem = correction_problem(fault);
    let skeleton = response_skeleton(response, ProviderSchemaDialect::Standard)?;
    let response = serde_json::to_string(response).map_err(|_| NodeRunnerError::Driver)?;
    Ok(format!(
        "Your previous final response was rejected mechanically and was not passed to the graph.\n\
         Validation error:\n{error}\n\
         {problem}\
         Response contract:\n{response}\n\
         {EXPECTED_SHAPE_HEADER}\n{skeleton}\n\
         Return a corrected provider response only: exactly an object with one field named \
         response. It must be valid JSON with no Markdown or commentary.\n\
         {START_REPLY_SENTENCE}"
    ))
}

/// Renders one mechanical correction turn in the already-open provider session, restating the
/// provider's machine-readable schema rather than the contract.
pub(crate) fn render_agent_correction_with_schema(
    response: &NodeResponseContract,
    error: &NodeResponseError,
    fault: Option<EnvelopeFault>,
    dialect: ProviderSchemaDialect,
) -> Result<String, NodeRunnerError> {
    let response_schema = serde_json::to_string(&response.provider_schema(dialect))
        .map_err(|_| NodeRunnerError::Driver)?;
    let problem = correction_problem(fault);
    let header = expected_shape_header(dialect);
    let skeleton = response_skeleton(response, dialect)?;
    Ok(format!(
        "Your previous final response was rejected mechanically and was not passed to the graph.\n\
         Validation error:\n{error}\n\
         {problem}\
         Response schema:\n{response_schema}\n\
         {header}\n{skeleton}\n\
         Return a corrected provider response only: exactly an object with one field named \
         response whose value matches the schema above. It must be valid JSON with no Markdown \
         or commentary.\n\
         {START_REPLY_SENTENCE}"
    ))
}

pub(super) fn correction_problem(fault: Option<EnvelopeFault>) -> String {
    fault.map_or_else(String::new, |fault| {
        format!("Problem:\n{}\n", fault.problem())
    })
}
