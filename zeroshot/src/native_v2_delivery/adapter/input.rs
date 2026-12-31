use serde::Deserialize;

use super::*;
use crate::issue_tracker::{IssueField, IssueTracker, parse_issue_field};
use crate::source_code_provider::valid_delivery_description;

const LEGACY_TITLE: &str = "feat: complete Zeroshot task";
const LEGACY_DESCRIPTION: &str = "Created by Zeroshot v2.";
const ISSUE_RULE: &str = "expected a positive decimal within the u64 range without leading zeros or a supported issue URL (an empty string is allowed in a full manifest)";

/// Only field names, array indices and static rules may enter delivery diagnostics.
#[derive(Debug, thiserror::Error)]
#[error("{field}: {rule}")]
pub(super) struct DeliveryInputError {
    field: String,
    rule: &'static str,
}

fn invalid(field: impl Into<String>, rule: &'static str) -> DeliveryInputError {
    DeliveryInputError {
        field: field.into(),
        rule,
    }
}

impl From<DeliveryInputError> for DeliveryStop {
    fn from(error: DeliveryInputError) -> Self {
        Self::failure(WorkerOutcome::malformed(), error.to_string())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ManifestInput {
    title: String,
    description: String,
    issue_number: Option<String>,
    #[serde(default)]
    review_responses: Vec<SourceReviewResponse>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct LegacyIssueInput {
    issue_number: String,
}

pub(super) struct PreparedDeliveryInput {
    pub(super) title: String,
    pub(super) description: String,
    pub(super) issue: Option<IssueField>,
    pub(super) review_responses: Vec<SourceReviewResponse>,
}

impl PreparedDeliveryInput {
    /// The issue a review closes in its own repository, or the lines that link any other issue.
    /// `Closes owner/repo#n` names a GitHub.com issue only when the review lives on GitHub.com.
    pub(super) fn review_issue(
        &self,
        repository: &str,
        github_com: bool,
    ) -> (Option<SourceDeliveryIssue>, Option<String>) {
        let issue = match &self.issue {
            None => return (None, None),
            Some(IssueField::Number(number)) => {
                return (Some(SourceDeliveryIssue { number: *number }), None);
            }
            Some(IssueField::Url(issue)) => issue,
        };
        let link = format!("Issue: {}", issue.url);
        match (issue.tracker, issue.github_issue()) {
            (IssueTracker::GitHub, Some((owner_repository, number))) if github_com => {
                if owner_repository.eq_ignore_ascii_case(repository) {
                    (Some(SourceDeliveryIssue { number }), None)
                } else {
                    (None, Some(format!("Closes {}", issue.key)))
                }
            }
            (IssueTracker::Linear, _) => (None, Some(format!("Fixes {}\n\n{link}", issue.key))),
            _ => (None, Some(link)),
        }
    }
}

pub(super) fn delivery_input(input: &Value) -> Result<PreparedDeliveryInput, DeliveryInputError> {
    if input.is_null() {
        return Ok(legacy_input(None));
    }
    // Never format serde errors: they can contain rejected values or unknown field names.
    let malformed = || {
        invalid(
            "input",
            "expected a delivery manifest with string title and description, optional string issueNumber and reviewResponses array, a legacy issueNumber object, or null",
        )
    };
    if let Ok(input) = serde_json::from_value::<ManifestInput>(input.clone()) {
        if !valid_delivery_description(&input.description) {
            return Err(invalid(
                "description",
                "must not contain reserved zeroshot-delivery generated-body start or end markers",
            ));
        }
        validate_responses(&input.review_responses)?;
        let issue = parse_issue_field(input.issue_number.as_deref().unwrap_or_default())
            .map_err(|_| invalid("issueNumber", ISSUE_RULE))?;
        return Ok(PreparedDeliveryInput {
            review_responses: input.review_responses,
            title: titled_for(issue.as_ref(), input.title),
            description: input.description,
            issue,
        });
    }
    let input: LegacyIssueInput = serde_json::from_value(input.clone()).map_err(|_| malformed())?;
    // The legacy input names exactly one issue.
    let issue =
        parse_issue_field(&input.issue_number).map_err(|_| invalid("issueNumber", ISSUE_RULE))?;
    Ok(legacy_input(Some(issue.ok_or_else(|| {
        invalid(
            "issueNumber",
            "must name an issue in a legacy issue-only input",
        )
    })?)))
}

fn legacy_input(issue: Option<IssueField>) -> PreparedDeliveryInput {
    PreparedDeliveryInput {
        review_responses: Vec::new(),
        title: titled_for(issue.as_ref(), LEGACY_TITLE.to_owned()),
        description: LEGACY_DESCRIPTION.to_owned(),
        issue,
    }
}

/// Jira links a review and its commits by the issue key in their title, so the key leads.
fn titled_for(issue: Option<&IssueField>, title: String) -> String {
    let Some(IssueField::Url(issue)) = issue else {
        return title;
    };
    if issue.tracker != IssueTracker::Jira || has_token(&title, &issue.key) {
        return title;
    }
    if title.trim().is_empty() {
        return issue.key.clone();
    }
    format!("{}: {title}", issue.key)
}

/// Whether `key` appears as a whole token, ignoring case: `PAY-412` is not inside `PAY-4120`.
fn has_token(text: &str, key: &str) -> bool {
    let text = text.to_ascii_uppercase();
    let word =
        |byte: Option<&u8>| byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
    text.match_indices(key).any(|(start, _)| {
        let end = start + key.len();
        !word(text.as_bytes().get(end))
            && !start
                .checked_sub(1)
                .is_some_and(|before| word(text.as_bytes().get(before)))
    })
}

#[cfg(test)]
#[path = "input/tests.rs"]
mod tests;

pub(super) fn review_responses(input: &Value) -> Result<(), DeliveryInputError> {
    let responses = input.as_array().ok_or_else(|| {
        invalid(
            "reviewResponses",
            "must be an array of external review replies",
        )
    })?;
    for (index, response) in responses.iter().enumerate() {
        for field in ["threadId", "version", "response"] {
            if !response.get(field).is_some_and(Value::is_string) {
                return Err(invalid(
                    format!("reviewResponses[{index}].{field}"),
                    "must be a string",
                ));
            }
        }
        if !matches!(
            response.get("disposition").and_then(Value::as_str),
            Some("addressed" | "declined")
        ) {
            return Err(invalid(
                format!("reviewResponses[{index}].disposition"),
                "must be addressed or declined",
            ));
        }
    }
    let responses: Vec<SourceReviewResponse> =
        serde_json::from_value(input.clone()).map_err(|_| {
            invalid(
                "reviewResponses",
                "each reply must contain exactly threadId, version, disposition and response",
            )
        })?;
    validate_responses(&responses)
}

fn validate_responses(responses: &[SourceReviewResponse]) -> Result<(), DeliveryInputError> {
    if responses.len() > 1000 {
        return Err(invalid(
            "reviewResponses",
            "must contain at most 1000 responses",
        ));
    }
    if !serde_json::to_vec(responses).is_ok_and(|bytes| bytes.len() <= 1024 * 1024) {
        return Err(invalid(
            "reviewResponses",
            "must serialize to at most 1048576 bytes",
        ));
    }
    let mut ids = std::collections::BTreeSet::new();
    for (index, response) in responses.iter().enumerate() {
        let error = |field: &str, rule| invalid(format!("reviewResponses[{index}].{field}"), rule);
        if response.thread_id.is_empty()
            || response.thread_id.len() > 2048
            || response.thread_id.chars().any(char::is_control)
        {
            return Err(error(
                "threadId",
                "must be nonempty, at most 2048 bytes, and contain no control characters",
            ));
        }
        if !ids.insert(&response.thread_id) {
            return Err(error(
                "threadId",
                "must be unique; only one response per external review thread is allowed",
            ));
        }
        if response.version.len() != 64 || !response.version.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(error(
                "version",
                "expected exactly 64 ASCII hexadecimal characters from the supplied external review thread version",
            ));
        }
        if response.response.trim().is_empty()
            || response.response.len() > 64 * 1024
            || response
                .response
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(error(
                "response",
                "must be nonblank, at most 65536 bytes, and contain no control characters except newline and tab",
            ));
        }
    }
    Ok(())
}
