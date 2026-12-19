//! Last trusted delivery observation, independent of run settlement and recovery authority.

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use crate::{
    SourceBranchId, SourceForgeBaseUrl, SourceForgeProviderId, SourceRepositoryId,
    SourceRevisionId, UnixTimestampMillis,
};

/// Optional JSON-RPC envelope extension for run/list, status, watch, force and suspend.
/// Strict v5 clients omit the flag. Older servers ignore it and return the original shape.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
// Preserve the existing generated request schema names and their external references.
#[schemars(rename = "JsonRpcRequest")]
pub struct RunObservationRequest<P> {
    #[serde(flatten)]
    pub request: crate::JsonRpcRequest<P>,
    /// Request the latest confirmed delivery status on this result or watch subscription.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_delivery_status: bool,
    /// Include a scheduled retry time on waiting executions for this request or watch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_provider_retries: bool,
}

/// Observed publication or review state for one exact candidate.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryReviewState {
    Pushed,
    Open,
    Conflict,
    Closed,
    Merged,
}

/// The delivery adapter's evaluation of checks required for the observed head.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryChecks {
    NotRequired,
    Pending,
    Passed,
    Failed,
}

/// Explicit queue evidence. Absence means membership is unknown or unsupported.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryQueue {
    Queued,
    Inactive,
}

/// Last confirmed delivery facts. The forge may have changed since this observation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "DeliveryStatusWire", rename_all = "camelCase")]
pub struct DeliveryStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub repository: String,
    pub head_branch: String,
    pub head_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub state: DeliveryReviewState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<DeliveryChecks>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_queue: Option<DeliveryQueue>,
    pub observed_at: UnixTimestampMillis,
}

impl DeliveryStatus {
    /// Validate public values even when constructed in-process. The producer separately
    /// binds the observation and any review link to the authorized source and execution.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let identity_valid = SourceRepositoryId::new(&self.repository).is_ok()
            && !self.repository.trim().is_empty()
            && !self.repository.contains("://")
            && SourceBranchId::new(&self.head_branch).is_ok()
            && SourceRevisionId::new(&self.head_revision).is_ok()
            && self.provider.as_ref().is_none_or(|id| {
                SourceForgeProviderId::new(id).is_ok()
                    && id.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')
                    })
            });
        if !identity_valid {
            return false;
        }
        if self.state == DeliveryReviewState::Pushed {
            return self.pull_request_id.is_none()
                && self.url.is_none()
                && self.checks.is_none()
                && self.merge_queue.is_none();
        }
        self.provider.is_some()
            && self
                .pull_request_id
                .as_deref()
                .is_some_and(|id| self.valid_review_id(id))
            && self
                .url
                .as_ref()
                .is_none_or(|link| SourceForgeBaseUrl::new(link).is_ok())
            && self.merge_queue.is_none_or(|queue| {
                self.provider.as_deref() == Some("source.github")
                    && (queue == DeliveryQueue::Inactive || self.state == DeliveryReviewState::Open)
            })
    }

    fn valid_review_id(&self, id: &str) -> bool {
        if id.is_empty() || id.len() > 256 {
            return false;
        }
        match self.provider.as_deref() {
            Some("source.github" | "source.gitlab" | "source.azure-devops" | "source.forgejo") => {
                !id.starts_with('0')
                    && id.bytes().all(|byte| byte.is_ascii_digit())
                    && id.parse::<u64>().is_ok()
            }
            _ => !id.contains("://") && !id.chars().any(|c| c.is_control() || c.is_whitespace()),
        }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct DeliveryStatusWire {
    provider: Option<SourceForgeProviderId>,
    repository: SourceRepositoryId,
    head_branch: SourceBranchId,
    head_revision: SourceRevisionId,
    #[schemars(length(min = 1, max = 256))]
    pull_request_id: Option<String>,
    url: Option<SourceForgeBaseUrl>,
    state: DeliveryReviewState,
    checks: Option<DeliveryChecks>,
    merge_queue: Option<DeliveryQueue>,
    observed_at: UnixTimestampMillis,
}

impl TryFrom<DeliveryStatusWire> for DeliveryStatus {
    type Error = &'static str;

    fn try_from(wire: DeliveryStatusWire) -> Result<Self, Self::Error> {
        let status = Self {
            provider: wire.provider.map(|id| id.to_string()),
            repository: wire.repository.to_string(),
            head_branch: wire.head_branch.to_string(),
            head_revision: wire.head_revision.to_string(),
            pull_request_id: wire.pull_request_id,
            url: wire.url.map(|link| link.to_string()),
            state: wire.state,
            checks: wire.checks,
            merge_queue: wire.merge_queue,
            observed_at: wire.observed_at,
        };
        status
            .is_valid()
            .then_some(status)
            .ok_or("invalid delivery status")
    }
}

impl JsonSchema for DeliveryStatus {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "DeliveryStatus".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = DeliveryStatusWire::json_schema(generator);
        schema.ensure_object().insert("allOf".into(), serde_json::json!([
            {
                "if": {"properties": {"state": {"const": "pushed"}}},
                "then": {"properties": {
                    "pullRequestId": {"type": "null"}, "url": {"type": "null"},
                    "checks": {"type": "null"}, "mergeQueue": {"type": "null"}
                }},
                "else": {
                    "required": ["provider", "pullRequestId"],
                    "properties": {"provider": {"type": "string"}, "pullRequestId": {"type": "string"}}
                }
            },
            {
                "if": {"required": ["mergeQueue"], "properties": {"mergeQueue": {"type": "string"}}},
                "then": {"properties": {"provider": {"const": "source.github"}}}
            },
            {
                "if": {"required": ["mergeQueue"], "properties": {"mergeQueue": {"const": "queued"}}},
                "then": {"properties": {"state": {"const": "open"}}}
            }
        ]));
        schema
    }
}
