//! Bounded review verdict shape shared by verifier responses.
//!
//! A review verdict is provider output like any other, but its natural shape is unbounded: finding
//! lists, quoted diffs, and per-file notes all fit in one object. The runner keeps the shape small
//! and names every way a turn can end without a readable verdict (`review_output_length`,
//! `review_output_empty`, `review_output_unfinished`), keeping the reviewed head instead of
//! discarding it and rejecting an oversized verdict with a mechanical correction that names the
//! offending field instead of restating the whole object. The runtime never charges a review turn a
//! budget of its own: a caller-declared output limit is passed through unchanged.

use std::{path::Path, time::Duration};

use openengine_cluster_protocol::{PayloadType, TokenCount};
use serde::Serialize;
use serde_json::{Value, json};

/// Delivery policy limit, not a fit guarantee: a verdict with more findings is rejected as a
/// shape fault, and the reviewer must re-ask with the most material ones. It bounds one reply, and
/// it never caps a caller-declared output limit.
pub(crate) const MAX_REVIEW_FINDINGS: usize = 8;
/// Maximum character count of one finding summary.
pub(crate) const MAX_REVIEW_FINDING_SUMMARY_CHARS: usize = 400;
/// Maximum character count of an optional `file:line` location.
pub(crate) const MAX_REVIEW_LOCATION_CHARS: usize = 256;
/// Maximum character count of a separate short verdict string.
pub(crate) const MAX_REVIEW_VERDICT_CHARS: usize = 64;
/// Maximum character count of the prospective change description / feedback message.
pub(crate) const MAX_REVIEW_MESSAGE_CHARS: usize = 4_000;

pub(crate) const FINDINGS_FIELD: &str = "findings";
pub(crate) const SUMMARY_FIELD: &str = "summary";
pub(crate) const LOCATION_FIELD: &str = "location";
pub(crate) const VERDICT_FIELD: &str = "verdict";
pub(crate) const TRUNCATED_FIELD: &str = "truncated";
pub(crate) const CRITERIA_FIELD: &str = "criteria";
pub(crate) const CRITERION_ID_FIELD: &str = "id";
pub(crate) const CRITERION_PASS_FIELD: &str = "pass";
pub(crate) const CRITERION_REASON_FIELD: &str = "reason";
pub(crate) const HEAD_REVISION_FIELD: &str = "headRevision";
/// The provider stopped at its output limit before the verdict was complete.
pub(crate) const LENGTH_REASON: &str = "review_output_length";
/// The turn carried no final assistant message to read a verdict from.
pub(crate) const EMPTY_REASON: &str = "review_output_empty";
/// The reply ended mid-document instead of closing its JSON verdict.
pub(crate) const UNFINISHED_REASON: &str = "review_output_unfinished";
/// Prefix of the runtime-synthesized unreadable-verdict outcome, distinct from a provider reply.
pub(crate) const TRUNCATION_OUTCOME_PREFIX: &str = "review_output_truncated: ";
/// A verdict that broke the declared shape rather than the provider's output limit.
pub(crate) const INVALID_REASON: &str = "review_output_invalid";

/// Delivery policy limit, not a fit guarantee: one reply may report at most this many acceptance
/// criteria, and a larger set is a shape fault the reviewer narrows. It never caps a declared
/// output limit.
pub(crate) const MAX_REVIEW_CRITERIA: usize = 32;
/// Maximum character count of one criterion identifier.
pub(crate) const MAX_REVIEW_CRITERION_ID_CHARS: usize = 128;
/// Maximum character count of one criterion reason.
pub(crate) const MAX_REVIEW_CRITERION_REASON_CHARS: usize = 240;

/// Unified diffs above this many bytes are replaced with a structured summary before review.
pub(crate) const DIFF_SUMMARY_THRESHOLD_BYTES: usize = 64 * 1024;

/// Field names that carry a unified diff or patch in a review input.
const DIFF_FIELDS: [&str; 4] = ["diff", "patch", "unifiedDiff", "changeDiff"];
/// Field names that a verdict must never use to carry raw material instead of a reason.
const QUOTED_MATERIAL_FIELDS: [&str; 5] = ["diff", "patch", "logs", "log", "body"];

/// Classifies an exhausted review correction that is not empty and did not stop at the provider's
/// output limit. Only an unfinished JSON document is a truncation; every other parse, envelope, or
/// shape fault keeps the ordinary malformed outcome.
pub(crate) fn failure_reason(detail: &str) -> &'static str {
    let unfinished = [
        "EOF while parsing",
        "unexpected end of input",
        "ended before",
        "ran out of input",
    ];
    if unfinished.iter().any(|marker| detail.contains(marker)) {
        UNFINISHED_REASON
    } else {
        INVALID_REASON
    }
}

/// The named outcomes that keep the reviewed head instead of discarding the turn, in the order the
/// graph mirrors them as `truncated` signal labels. Each keeps the head for a different, separately
/// reported reason, and the terminal failure names the same reason as the run receipt.
pub(crate) const UNREADABLE_REASONS: [&str; 3] = [LENGTH_REASON, EMPTY_REASON, UNFINISHED_REASON];

/// True for the named outcomes that keep the reviewed head instead of discarding the turn.
pub(crate) fn is_unreadable(reason: &str) -> bool {
    UNREADABLE_REASONS.contains(&reason)
}

/// One attempt's provider evidence, retained in the run record so a lost verdict is always
/// attributable to a named outcome rather than to one generic rejection.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AttemptRecord {
    attempt: usize,
    reason: &'static str,
    stop_reason: Option<String>,
    output_tokens: Option<TokenCount>,
    reasoning_tokens: Option<TokenCount>,
    final_message_bytes: usize,
    detail: String,
}

impl AttemptRecord {
    pub(crate) fn new(
        attempt: usize,
        reason: &'static str,
        evidence: &super::TurnEvidence,
        detail: String,
    ) -> Self {
        Self {
            attempt,
            reason,
            stop_reason: evidence.stop_reason.clone(),
            output_tokens: evidence.output_tokens,
            reasoning_tokens: evidence.reasoning_tokens,
            final_message_bytes: evidence.final_message_bytes,
            detail,
        }
    }
}

/// True when a declared payload contains a verdict volume field anywhere in its structure.
///
/// Either the compact `criteria` array or the older `findings` list carries a review's verdict
/// entries, so both are volume-capped once the contract is known to be a bounded review. This is
/// not the bounded-review test: specialist review graphs also publish `findings` as ordinary
/// output, and detection uses `payload_has_criteria`.
pub(crate) fn payload_has_findings(payload: &PayloadType) -> bool {
    match payload {
        PayloadType::Record { fields } => fields.iter().any(|(name, field)| {
            matches!(name.as_str(), FINDINGS_FIELD | CRITERIA_FIELD)
                || payload_has_findings(&field.value_type)
        }),
        PayloadType::Array { items } => payload_has_findings(items),
        PayloadType::Null
        | PayloadType::Boolean
        | PayloadType::Integer
        | PayloadType::Number
        | PayloadType::String
        | PayloadType::Filepath
        | PayloadType::Enum { .. } => false,
    }
}

/// True when a declared diagnostic specifically carries the compact per-criterion verdict.
pub(crate) fn payload_has_criteria(payload: &PayloadType) -> bool {
    match payload {
        PayloadType::Record { fields } => fields.iter().any(|(name, field)| {
            name.as_str() == CRITERIA_FIELD || payload_has_criteria(&field.value_type)
        }),
        PayloadType::Array { items } => payload_has_criteria(items),
        PayloadType::Null
        | PayloadType::Boolean
        | PayloadType::Integer
        | PayloadType::Number
        | PayloadType::String
        | PayloadType::Filepath
        | PayloadType::Enum { .. } => false,
    }
}

/// Rejects an over-long verdict field, naming the exact field and its cap.
pub(crate) fn validate_review_value(path: &str, value: &Value) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Ok(());
    };
    if let Some(message) = object.get("message").and_then(Value::as_str) {
        if is_placeholder(message) {
            return Err(format!(
                "{path}.message still holds the request placeholder; report the actual verdict"
            ));
        }
        let chars = message.chars().count();
        if chars > MAX_REVIEW_MESSAGE_CHARS {
            return Err(format!(
                "{path}.message is {chars} characters; the maximum is {MAX_REVIEW_MESSAGE_CHARS}"
            ));
        }
    }
    if let Some(verdict) = object.get(VERDICT_FIELD).and_then(Value::as_str) {
        let chars = verdict.chars().count();
        if chars > MAX_REVIEW_VERDICT_CHARS {
            return Err(format!(
                "{path}.{VERDICT_FIELD} is {chars} characters; the maximum is \
                 {MAX_REVIEW_VERDICT_CHARS}"
            ));
        }
    }
    for field in QUOTED_MATERIAL_FIELDS {
        if object.contains_key(field) {
            return Err(format!(
                "{path}.{field} must not quote a diff, log, or file body; use a short reason"
            ));
        }
    }
    if let Some(criteria) = object.get(CRITERIA_FIELD).and_then(Value::as_array) {
        if criteria.len() > MAX_REVIEW_CRITERIA {
            return Err(format!(
                "{path}.{CRITERIA_FIELD} has {} items; the maximum is {MAX_REVIEW_CRITERIA} \
                 criteria",
                criteria.len()
            ));
        }
        for (index, criterion) in criteria.iter().enumerate() {
            let Some(criterion) = criterion.as_object() else {
                continue;
            };
            if let Some(id) = criterion.get(CRITERION_ID_FIELD).and_then(Value::as_str) {
                if is_placeholder(id) {
                    return Err(format!(
                        "{path}.{CRITERIA_FIELD}[{index}].{CRITERION_ID_FIELD} still holds the \
                         request placeholder; report the actual criterion id"
                    ));
                }
                let chars = id.chars().count();
                if chars > MAX_REVIEW_CRITERION_ID_CHARS {
                    return Err(format!(
                        "{path}.{CRITERIA_FIELD}[{index}].{CRITERION_ID_FIELD} is {chars} \
                         characters; the maximum is {MAX_REVIEW_CRITERION_ID_CHARS}"
                    ));
                }
            }
            if let Some(reason) = criterion
                .get(CRITERION_REASON_FIELD)
                .and_then(Value::as_str)
            {
                if is_placeholder(reason) {
                    return Err(format!(
                        "{path}.{CRITERIA_FIELD}[{index}].{CRITERION_REASON_FIELD} still holds the \
                         request placeholder; report the actual reason"
                    ));
                }
                let chars = reason.chars().count();
                if chars > MAX_REVIEW_CRITERION_REASON_CHARS {
                    return Err(format!(
                        "{path}.{CRITERIA_FIELD}[{index}].{CRITERION_REASON_FIELD} is {chars} \
                         characters; the maximum is {MAX_REVIEW_CRITERION_REASON_CHARS}"
                    ));
                }
            }
        }
    }
    let Some(findings) = object.get(FINDINGS_FIELD).and_then(Value::as_array) else {
        return Ok(());
    };
    if findings.len() > MAX_REVIEW_FINDINGS {
        return Err(format!(
            "{path}.{FINDINGS_FIELD} has {} items; the maximum is {MAX_REVIEW_FINDINGS} findings",
            findings.len()
        ));
    }
    for (index, finding) in findings.iter().enumerate() {
        let Some(finding) = finding.as_object() else {
            continue;
        };
        if let Some(summary) = finding.get(SUMMARY_FIELD).and_then(Value::as_str) {
            let chars = summary.chars().count();
            if chars > MAX_REVIEW_FINDING_SUMMARY_CHARS {
                return Err(format!(
                    "{path}.{FINDINGS_FIELD}[{index}].{SUMMARY_FIELD} is {chars} characters; the \
                     maximum is {MAX_REVIEW_FINDING_SUMMARY_CHARS}"
                ));
            }
        }
        if let Some(location) = finding.get(LOCATION_FIELD).and_then(Value::as_str) {
            let chars = location.chars().count();
            if chars > MAX_REVIEW_LOCATION_CHARS {
                return Err(format!(
                    "{path}.{FINDINGS_FIELD}[{index}].{LOCATION_FIELD} is {chars} characters; the \
                     maximum is {MAX_REVIEW_LOCATION_CHARS}"
                ));
            }
        }
    }
    Ok(())
}

fn is_placeholder(value: &str) -> bool {
    matches!(
        value.trim(),
        "<criterion id>" | "<short reason>" | "<overall reason>" | "<reason>"
    )
}

/// Adds the same caps to the provider schema so the model sees them before writing.
pub(crate) fn annotate_schema(schema: &mut Value, constraints: bool) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
        if let Some(findings) = properties.get_mut(FINDINGS_FIELD) {
            annotate_findings_schema(findings, constraints);
            if let Some(findings) = findings.as_object_mut() {
                findings.insert(
                    "description".to_owned(),
                    json!(format!(
                        "At most {MAX_REVIEW_FINDINGS} findings; never quote diffs. Each finding \
                         has a summary of at most {MAX_REVIEW_FINDING_SUMMARY_CHARS} characters \
                         and an optional file:line location."
                    )),
                );
            }
        }
        if let Some(criteria) = properties.get_mut(CRITERIA_FIELD) {
            annotate_criteria_schema(criteria, constraints);
            if let Some(criteria) = criteria.as_object_mut() {
                criteria.insert(
                    "description".to_owned(),
                    json!(format!(
                        "At most {MAX_REVIEW_CRITERIA} acceptance criteria. Each criterion has a \
                         short id, a boolean pass, and a reason of at most \
                         {MAX_REVIEW_CRITERION_REASON_CHARS} characters. Never paste diffs, logs, \
                         or file bodies."
                    )),
                );
            }
        }
        if let Some(message) = properties.get_mut("message") {
            annotate_string_schema(message, MAX_REVIEW_MESSAGE_CHARS, constraints);
        }
        if let Some(verdict) = properties.get_mut(VERDICT_FIELD) {
            annotate_string_schema(verdict, MAX_REVIEW_VERDICT_CHARS, constraints);
        }
    }
}

fn annotate_findings_schema(schema: &mut Value, constraints: bool) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if let Some(any_of) = object.get_mut("anyOf").and_then(Value::as_array_mut) {
        for branch in any_of {
            annotate_findings_schema(branch, constraints);
        }
        return;
    }
    if object.get("type").and_then(Value::as_str) != Some("array") {
        return;
    }
    if constraints {
        object.insert("maxItems".to_owned(), json!(MAX_REVIEW_FINDINGS));
    }
    if let Some(items) = object.get_mut("items") {
        annotate_finding(items, constraints);
    }
}

fn annotate_string_schema(schema: &mut Value, max_length: usize, constraints: bool) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if let Some(any_of) = object.get_mut("anyOf").and_then(Value::as_array_mut) {
        for branch in any_of {
            annotate_string_schema(branch, max_length, constraints);
        }
        return;
    }
    if constraints && object.get("type").and_then(Value::as_str) == Some("string") {
        object.insert("maxLength".to_owned(), json!(max_length));
    }
}

fn annotate_criteria_schema(schema: &mut Value, constraints: bool) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if let Some(any_of) = object.get_mut("anyOf").and_then(Value::as_array_mut) {
        for branch in any_of {
            annotate_criteria_schema(branch, constraints);
        }
        return;
    }
    if object.get("type").and_then(Value::as_str) != Some("array") {
        return;
    }
    if constraints {
        object.insert("maxItems".to_owned(), json!(MAX_REVIEW_CRITERIA));
    }
    let Some(properties) = object
        .get_mut("items")
        .and_then(|items| items.as_object_mut())
        .and_then(|items| items.get_mut("properties"))
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    if let Some(id) = properties.get_mut(CRITERION_ID_FIELD) {
        annotate_string_schema(id, MAX_REVIEW_CRITERION_ID_CHARS, constraints);
    }
    if let Some(reason) = properties.get_mut(CRITERION_REASON_FIELD) {
        annotate_string_schema(reason, MAX_REVIEW_CRITERION_REASON_CHARS, constraints);
    }
}

fn annotate_finding(schema: &mut Value, constraints: bool) {
    let Some(properties) = schema
        .as_object_mut()
        .and_then(|object| object.get_mut("properties"))
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    if let Some(summary) = properties.get_mut(SUMMARY_FIELD) {
        annotate_string_schema(summary, MAX_REVIEW_FINDING_SUMMARY_CHARS, constraints);
    }
    if let Some(location) = properties.get_mut(LOCATION_FIELD) {
        annotate_string_schema(location, MAX_REVIEW_LOCATION_CHARS, constraints);
    }
}

/// The shape caps, independent of the provider's output limit.
pub(crate) fn schema_description() -> String {
    format!(
        "At most {MAX_REVIEW_FINDINGS} findings; each summary is at most \
         {MAX_REVIEW_FINDING_SUMMARY_CHARS} characters, each optional location is a short \
         file:line of at most {MAX_REVIEW_LOCATION_CHARS} characters, the message is at most \
         {MAX_REVIEW_MESSAGE_CHARS} characters, and the verdict string is at most \
         {MAX_REVIEW_VERDICT_CHARS} characters. At most {MAX_REVIEW_CRITERIA} criteria, each \
         with a short id, a boolean pass, and a reason of at most \
         {MAX_REVIEW_CRITERION_REASON_CHARS} characters. Do not quote diffs, logs, or file bodies."
    )
}

/// A prompt line stating the verdict shape, so the model does not try to fill the provider's
/// declared output limit with quoted diffs. It never names or enforces a budget of its own: the
/// only output limit is the one the caller declared on the node.
pub(crate) fn guidance(diagnostic: &PayloadType, declared: Option<u32>) -> String {
    let limit = declared.map_or_else(String::new, |budget| {
        format!(" The provider output limit is {budget} tokens; shorten the verdict to fit it.")
    });
    let shape = if payload_has_criteria(diagnostic) {
        " Report every acceptance criterion as {id, pass, reason} and nothing else."
    } else {
        " Return the verdict with the bounded message and findings only."
    };
    format!(
        "Review verdict shape: {}.{limit}\n{shape} Never quote a diff, log, or file body.\n",
        schema_description()
    )
}

/// Append any structured finding summaries that the message does not already contain, so the
/// bounded findings still reach the repair worker through the message feedback channel.
pub(crate) fn merge_findings_into_message(value: &mut Value, _path: &str) -> Result<(), String> {
    let Some(object) = value.as_object_mut() else {
        return Ok(());
    };
    let message = object
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mut sections = Vec::new();
    if let Some(findings) = object.get(FINDINGS_FIELD).and_then(Value::as_array) {
        let mut lines = Vec::new();
        for finding in findings {
            let Some(finding) = finding.as_object() else {
                continue;
            };
            let Some(summary) = finding.get(SUMMARY_FIELD).and_then(Value::as_str) else {
                continue;
            };
            let summary = summary.trim();
            if summary.is_empty() || message.contains(summary) {
                continue;
            }
            match finding.get(LOCATION_FIELD).and_then(Value::as_str) {
                Some(location) if !location.trim().is_empty() => {
                    lines.push(format!("- {summary} ({})", location.trim()));
                }
                _ => lines.push(format!("- {summary}")),
            }
        }
        if !lines.is_empty() {
            sections.push(format!("Findings:\n{}", lines.join("\n")));
        }
    }
    if let Some(criteria) = object.get(CRITERIA_FIELD).and_then(Value::as_array) {
        let mut lines = Vec::new();
        for criterion in criteria {
            let Some(criterion) = criterion.as_object() else {
                continue;
            };
            let Some(id) = criterion.get(CRITERION_ID_FIELD).and_then(Value::as_str) else {
                continue;
            };
            let Some(reason) = criterion
                .get(CRITERION_REASON_FIELD)
                .and_then(Value::as_str)
            else {
                continue;
            };
            let id = id.trim();
            let reason = reason.trim();
            if id.is_empty() || reason.is_empty() || message.contains(reason) {
                continue;
            }
            let outcome =
                if criterion.get(CRITERION_PASS_FIELD).and_then(Value::as_bool) == Some(true) {
                    "pass"
                } else {
                    "fail"
                };
            lines.push(format!("- [{outcome}] {id}: {reason}"));
        }
        if !lines.is_empty() {
            sections.push(format!("Criteria:\n{}", lines.join("\n")));
        }
    }
    if sections.is_empty() {
        return Ok(());
    }
    let rendered = sections.join("\n\n");
    let message = if message.is_empty() {
        rendered
    } else {
        format!("{message}\n\n{rendered}")
    };
    // The structured fields are capped individually, so a full set can still exceed the message
    // cap. Keep the leading, most relevant feedback and name the truncation instead of rejecting a
    // successful verdict and losing its signals.
    let message = truncate_chars(message, MAX_REVIEW_MESSAGE_CHARS);
    object.insert("message".to_owned(), Value::String(message));
    Ok(())
}

fn truncate_chars(value: String, max: usize) -> String {
    if value.chars().count() <= max {
        return value;
    }
    let mut truncated: String = value.chars().take(max.saturating_sub(3)).collect();
    truncated.push_str("...");
    truncated
}

/// The smallest value that satisfies a declared payload type. Truncation replaces a missing
/// verifier answer, so the runtime must still be able to build a valid response envelope without
/// inventing review content.
pub(crate) fn default_payload_value(payload: &PayloadType) -> Value {
    match payload {
        PayloadType::Null => Value::Null,
        PayloadType::Boolean => json!(false),
        PayloadType::Integer => json!(0),
        PayloadType::Number => json!(0.0),
        PayloadType::String => json!(""),
        PayloadType::Record { fields } => Value::Object(
            fields
                .iter()
                .filter(|(_, field)| field.required)
                .map(|(name, field)| {
                    (
                        name.as_str().to_owned(),
                        default_payload_value(&field.value_type),
                    )
                })
                .collect(),
        ),
        PayloadType::Array { .. } => json!([]),
        PayloadType::Filepath => json!("."),
        PayloadType::Enum { values } => values
            .values()
            .first()
            .map_or(Value::Null, |label| json!(label.as_str())),
    }
}

/// A diagnostic that carries the truncation explanation in its required `message` field while
/// satisfying the rest of the declared shape.
pub(crate) fn diagnostic_with_message(payload: &PayloadType, message: &str) -> Value {
    match payload {
        PayloadType::String => json!(message),
        PayloadType::Record { fields } => Value::Object(
            fields
                .iter()
                .filter(|(_, field)| field.required)
                .map(|(name, field)| {
                    let value = if name.as_str() == "message" {
                        json!(message)
                    } else {
                        default_payload_value(&field.value_type)
                    };
                    (name.as_str().to_owned(), value)
                })
                .collect(),
        ),
        _ => default_payload_value(payload),
    }
}

/// A unified diff found in a review input, counted rather than copied.
#[derive(Default)]
struct DiffFile {
    path: String,
    hunks: usize,
    added: usize,
    removed: usize,
}

/// A review input after diff bounding, plus whether a summary replaced the full diff.
pub(crate) struct BoundedReviewInput {
    pub(crate) value: Value,
    pub(crate) summarized: bool,
}

/// Replaces an oversized unified diff in a review input with a structured summary.
///
/// The summary names changed files and counts hunks and added/removed lines, and carries the
/// caller's acceptance criteria. Non-review inputs are returned unchanged.
pub(crate) fn bound_input(input: &Value, review: bool) -> BoundedReviewInput {
    if !review {
        return BoundedReviewInput {
            value: input.clone(),
            summarized: false,
        };
    }
    let mut value = input.clone();
    let summarized = summarize_diffs(&mut value);
    BoundedReviewInput { value, summarized }
}

fn summarize_diffs(value: &mut Value) -> bool {
    let mut summarized = false;
    match value {
        Value::Object(object) => {
            let criteria = acceptance_criteria(object);
            let candidates = object
                .iter()
                .filter(|(field, value)| {
                    let Some(text) = value.as_str() else {
                        return false;
                    };
                    text.len() > DIFF_SUMMARY_THRESHOLD_BYTES
                        && DIFF_FIELDS.contains(&field.as_str())
                })
                .map(|(field, value)| {
                    (field.clone(), value.as_str().unwrap_or_default().to_owned())
                })
                .collect::<Vec<_>>();
            for (field, diff) in candidates {
                object.insert(field, summarize_text(&diff, &criteria));
                summarized = true;
            }
            for child in object.values_mut() {
                summarized |= summarize_diffs(child);
            }
        }
        Value::Array(items) => {
            for child in items {
                summarized |= summarize_diffs(child);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
    summarized
}

/// Summarizes an oversized string field while keeping any non-diff setup or check evidence.
fn summarize_text(text: &str, criteria: &[String]) -> Value {
    if let Ok(mut parsed) = serde_json::from_str::<Value>(text) {
        if summarize_known_diffs(&mut parsed) {
            return parsed;
        }
    }
    diff_summary(text, criteria)
}

fn summarize_known_diffs(value: &mut Value) -> bool {
    let mut summarized = false;
    match value {
        Value::Object(object) => {
            let criteria = acceptance_criteria(object);
            for (field, child) in object.iter_mut() {
                let Some(text) = child.as_str() else {
                    continue;
                };
                if DIFF_FIELDS.contains(&field.as_str()) {
                    *child = summarize_text(text, &criteria);
                    summarized = true;
                } else {
                    summarized |= summarize_known_diffs(child);
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                summarized |= summarize_known_diffs(child);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
    summarized
}

fn acceptance_criteria(object: &serde_json::Map<String, Value>) -> Vec<String> {
    for field in ["acceptanceCriteria", "acceptance_criteria", "criteria"] {
        if let Some(items) = object.get(field).and_then(Value::as_array) {
            let criteria = items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .take(MAX_REVIEW_CRITERIA)
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>();
            if !criteria.is_empty() {
                return criteria;
            }
        }
    }
    object
        .get("task")
        .and_then(Value::as_str)
        .map(|task| {
            task.lines()
                .map(str::trim)
                .filter(|line| line.starts_with("- ") || line.starts_with("* "))
                .map(|line| {
                    line.trim_start_matches("- ")
                        .trim_start_matches("* ")
                        .trim()
                })
                .filter(|line| !line.is_empty())
                .take(MAX_REVIEW_CRITERIA)
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

fn diff_summary(diff: &str, criteria: &[String]) -> Value {
    let context = ["diff --git ", "\n--- a/", "\n@@ "]
        .into_iter()
        .filter_map(|marker| diff.find(marker))
        .min()
        .map(|start| diff[..start].trim())
        .filter(|context| !context.is_empty());
    let mut files: Vec<DiffFile> = Vec::new();
    let mut current: Option<DiffFile> = None;
    for line in diff.lines() {
        if let Some(path) = line
            .strip_prefix("diff --git ")
            .and_then(|rest| rest.rsplit_once(" b/"))
            .map(|(_, path)| path)
        {
            if let Some(file) = current.take() {
                files.push(file);
            }
            current = Some(DiffFile {
                path: path.to_owned(),
                ..DiffFile::default()
            });
            continue;
        }
        if line.starts_with("@@") {
            if let Some(file) = current.as_mut() {
                file.hunks += 1;
            }
            continue;
        }
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if let Some(file) = current.as_mut() {
            if line.starts_with('+') {
                file.added += 1;
            } else if line.starts_with('-') {
                file.removed += 1;
            }
        }
    }
    if let Some(file) = current {
        files.push(file);
    }
    let added = files.iter().map(|file| file.added).sum::<usize>();
    let removed = files.iter().map(|file| file.removed).sum::<usize>();
    let hunks = files.iter().map(|file| file.hunks).sum::<usize>();
    json!({
        "kind": "diff_summary",
        "filesChanged": files.len(),
        "files": files
            .iter()
            .map(|file| json!({
                "path": file.path,
                "hunks": file.hunks,
                "added": file.added,
                "removed": file.removed
            }))
            .collect::<Vec<_>>(),
        "hunks": hunks,
        "added": added,
        "removed": removed,
        "acceptanceCriteria": criteria,
        "context": context,
        "omittedDiffBytes": diff.len()
    })
}

/// A compact serialized review input for a reduced retry: the bounded summary, never the diff.
pub(crate) fn reduced_input_json(input: &Value) -> String {
    serde_json::to_string(&bound_input(input, true).value)
        .unwrap_or_else(|_| "{\"input\":\"unavailable\"}".to_owned())
}

/// Prompt guidance for every reviewer: never turn a review into a tree walk.
pub(crate) fn input_guidance(summarized: bool) -> &'static str {
    if summarized {
        "The input carries a structured change summary instead of the full diff. Do not re-read \
         the whole tree or paste file bodies; inspect only files named by the summary when needed.\n"
    } else {
        "Do not re-read the whole tree or paste diffs, logs, or file bodies; inspect only the \
         changed files and callers needed to decide each criterion.\n"
    }
}

/// Named attempts of the bounded review retry ladder, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReviewAttempt {
    ReducedInput,
    VerdictOnly,
}

impl ReviewAttempt {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::ReducedInput => "reduced input",
            Self::VerdictOnly => "verdict-only",
        }
    }
}

/// The attempt that follows the given number of completed corrections. Every named unreadable
/// outcome asks for a verdict-only reply immediately, because repeating the full input is what made
/// the turn too long in the first place. A `review_output_length` turn is re-asked rather than
/// dropped: the provider's limit is fixed for the node, so the only way to fit is the compact
/// verdict shape the verdict-only attempt requests.
pub(crate) fn attempt_after(corrections: usize, reason: &str) -> ReviewAttempt {
    if is_unreadable(reason) || corrections > 1 {
        ReviewAttempt::VerdictOnly
    } else {
        ReviewAttempt::ReducedInput
    }
}

/// A short phrase naming why the previous turn produced no readable verdict.
pub(crate) fn reason_phrase(reason: &str) -> &'static str {
    match reason {
        LENGTH_REASON => "stopped at the provider output limit before the verdict ended",
        EMPTY_REASON => "carried no final assistant message",
        UNFINISHED_REASON => "ended mid-JSON before the verdict was closed",
        _ => "did not match the bounded verdict shape",
    }
}

/// A verdict-only retry request: the compact skeleton, the named reason, and no prose.
pub(crate) struct VerdictOnlyRequest<'a> {
    pub(crate) contract: &'a super::NodeResponseContract,
    pub(crate) error: &'a super::NodeResponseError,
    pub(crate) attempt: ReviewAttempt,
    pub(crate) reason: &'a str,
    pub(crate) dialect: super::ProviderSchemaDialect,
}

pub(crate) fn verdict_only_prompt(request: VerdictOnlyRequest<'_>) -> String {
    let VerdictOnlyRequest {
        contract,
        error,
        attempt,
        reason,
        dialect,
    } = request;
    let skeleton = serde_json::to_string(&verdict_skeleton(contract, dialect))
        .unwrap_or_else(|_| "{\"response\":null}".to_owned());
    format!(
        "Review attempt ({}) after an unreadable verdict ({reason}): the previous reply {}. Return \
         only the bounded verdict object and no prose. Do not re-read the whole tree, and never \
         quote a diff, log, or file body. Rejection detail: {}\nRequired response skeleton:\n{skeleton}\n",
        attempt.label(),
        reason_phrase(reason),
        error
    )
}

pub(super) fn verdict_skeleton(
    contract: &super::NodeResponseContract,
    dialect: super::ProviderSchemaDialect,
) -> Value {
    let super::NodeResponseContract::Verifier {
        output,
        signals,
        diagnostic: diagnostic_schema,
    } = contract
    else {
        return json!({"response": null});
    };
    let bounded_review = contract.is_bounded_review();
    let mut actual = serde_json::Map::new();
    for (name, labels) in signals {
        // The schema for this turn omits optional signals such as `truncated`; a skeleton that
        // asked for them would name a field the provider schema forbids.
        if super::prompt::is_optional_signal(name, bounded_review) {
            continue;
        }
        let label = labels
            .values()
            .iter()
            .find(|label| label.as_str() == "rejected")
            .or_else(|| labels.values().first())
            .map_or("", |label| label.as_str());
        if !label.is_empty() {
            actual.insert(name.as_str().to_owned(), json!(label));
        }
    }
    let mut diagnostic = skeleton_payload_value(diagnostic_schema, "<overall reason>", dialect);
    if has_field(diagnostic_schema, CRITERIA_FIELD)
        && let Value::Object(object) = &mut diagnostic
    {
        object.insert(
            CRITERIA_FIELD.to_owned(),
            json!([{
                CRITERION_ID_FIELD: "<criterion id>",
                CRITERION_PASS_FIELD: false,
                CRITERION_REASON_FIELD: "<short reason>"
            }]),
        );
    }
    json!({
        "response": {
            "output": skeleton_payload_value(output, "<output>", dialect),
            "signals": actual,
            "diagnostic": diagnostic
        }
    })
}

/// A minimally valid example for the turn's dialect. The standard dialect may omit optional
/// fields; the strict dialect's schema requires every property, so the example carries each one
/// with a value of its declared type.
fn skeleton_payload_value(
    payload: &PayloadType,
    message: &str,
    dialect: super::ProviderSchemaDialect,
) -> Value {
    match payload {
        PayloadType::Null => Value::Null,
        PayloadType::Boolean => json!(false),
        PayloadType::Integer => json!(0),
        PayloadType::Number => json!(0.0),
        PayloadType::String => json!(message),
        PayloadType::Filepath => json!("."),
        PayloadType::Enum { values } => values
            .values()
            .first()
            .map_or(Value::Null, |label| json!(label.as_str())),
        PayloadType::Array { .. } => json!([]),
        PayloadType::Record { fields } => Value::Object(
            fields
                .iter()
                .filter(|(_, field)| {
                    field.required || dialect == super::ProviderSchemaDialect::OpenAiStrict
                })
                .map(|(name, field)| {
                    let value = if name.as_str() == "message" {
                        json!(message)
                    } else {
                        skeleton_payload_value(&field.value_type, "", dialect)
                    };
                    (name.as_str().to_owned(), value)
                })
                .collect(),
        ),
    }
}

fn has_field(payload: &PayloadType, wanted: &str) -> bool {
    match payload {
        PayloadType::Record { fields } => fields
            .iter()
            .any(|(name, field)| name.as_str() == wanted || has_field(&field.value_type, wanted)),
        PayloadType::Array { items } => has_field(items, wanted),
        PayloadType::Null
        | PayloadType::Boolean
        | PayloadType::Integer
        | PayloadType::Number
        | PayloadType::String
        | PayloadType::Filepath
        | PayloadType::Enum { .. } => false,
    }
}

/// A run-record receipt for an exhausted review attempt: the kept head plus every attempt's
/// named reason and provider evidence.
///
/// `headRevision` is host-authored provenance, and it is `null` only when the run supplied none (a
/// plain task, or a host that did not resolve a review scope). The reviewer then verified whatever
/// head its own workspace held, which `workspace_revision` reads. `headSource` says which of the
/// two the receipt describes, so an absent revision is reported rather than mistaken for an empty
/// or unknown commit id. Delivery never manufactures this revision: the receipt is written inside
/// the review turn, before a delivery commit exists.
pub(crate) fn truncation_receipt(
    head: Option<String>,
    source: &str,
    reason: &str,
    records: &[AttemptRecord],
) -> Value {
    json!({
        "reviewReceipt": {
            HEAD_REVISION_FIELD: head,
            "headSource": source,
            "reason": reason,
            "attempts": records.len(),
            "records": records,
        }
    })
}

/// One bounded attempt record for an exhausted review receipt, with the lane's own credentials
/// removed before the rejected reply is stored or emitted.
pub(crate) fn correction_detail(
    reason: &str,
    diagnostic: &super::NodeResponseError,
    redactions: &[String],
) -> String {
    let mut detail = format!("{reason}: {}", diagnostic.diagnostic());
    if let Some(rejected) = diagnostic.rejected() {
        // Redact the whole reply before bounding it: an exact-match replacement cannot see a
        // credential whose tail was already cut away.
        let rejected =
            crate::native_v2_capsule::provider_process::safe_provider_text(rejected, redactions);
        detail.push_str("; rejected reply: ");
        detail.push_str(&super::bounded_response_excerpt(&rejected));
    }
    crate::native_v2_capsule::provider_process::safe_provider_text(&detail, redactions)
}

/// Reads the checkout's committed `HEAD` for a review whose input declared no review scope.
///
/// The review receipt is emitted before delivery, so a delivery commit cannot be named here. This
/// is the revision the reviewer actually read. Every failure — no workspace, an unborn repository,
/// an error, a timeout, or a non-hex answer — is unavailable provenance, never a run failure.
pub(crate) async fn workspace_revision(workspace: Option<&Path>) -> Option<String> {
    let workspace = workspace?;
    let mut command = tokio::process::Command::new("git");
    command
        .arg("-c")
        .arg(format!("safe.directory={}", workspace.display()))
        .arg("-C")
        .arg(workspace)
        .arg("rev-parse")
        .arg("--verify")
        .arg("HEAD^{commit}")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(10), command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let revision = String::from_utf8(output.stdout).ok()?;
    let revision = revision.trim();
    if !matches!(revision.len(), 40 | 64) || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    Some(revision.to_owned())
}

/// Reads the reviewed head revision from explicit, host-owned review-input fields only.
///
/// Free-text feedback is caller material and may quote an unrelated commit, so it is never
/// searched for provenance.
pub(crate) fn head_revision(input: &Value) -> Option<String> {
    fn text(object: &serde_json::Map<String, Value>, field: &str) -> Option<String> {
        object
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
    }

    fn nested(value: &Value, depth: usize) -> Option<String> {
        if depth == 0 {
            return None;
        }
        let object = value.as_object()?;
        for field in [HEAD_REVISION_FIELD, "reviewHead", "sourceRevision"] {
            if let Some(revision) = text(object, field) {
                return Some(revision);
            }
        }
        for field in ["reviewScope", "context", "delivery"] {
            if let Some(revision) = object.get(field).and_then(|value| nested(value, depth - 1)) {
                return Some(revision);
            }
        }
        None
    }

    nested(input, 3)
}
