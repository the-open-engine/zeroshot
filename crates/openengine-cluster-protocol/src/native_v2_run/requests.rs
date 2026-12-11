//! Human request contracts and the read-only vector-backed inbox.
use std::collections::BTreeMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use crate::{
    EnumLabel, FieldName, NonEmptyEnumSet, NodeName, PayloadType, RunId, UnixTimestampMillis,
    VectorId,
};

/// The question and result shape declared by a host-run request verifier.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunRequest {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub artifacts: crate::PublishedFiles,
    pub id: VectorId,
    pub text: String,
    pub signals: BTreeMap<FieldName, NonEmptyEnumSet>,
    pub output: PayloadType,
    pub expires_at: UnixTimestampMillis,
}

/// A person's complete verifier result; diagnostics and artifacts remain host-owned.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RequestAnswer {
    pub signals: BTreeMap<FieldName, EnumLabel>,
    pub output: serde_json::Value,
}

/// Resolution checked by the host before successor admission.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum RequestResolution {
    Answer {
        #[serde(default, rename = "requestId", skip_serializing_if = "Option::is_none")]
        request_id: Option<crate::VectorId>,
        #[serde(
            default,
            rename = "answerVectorId",
            skip_serializing_if = "Option::is_none"
        )]
        answer_vector_id: Option<VectorId>,
        answer: RequestAnswer,
    },
    Expiry {
        #[serde(default, rename = "requestId", skip_serializing_if = "Option::is_none")]
        request_id: Option<crate::VectorId>,
    },
}

impl RequestResolution {
    pub fn with_answer_vector_id(mut self, id: Option<VectorId>) -> Self {
        if let Self::Answer {
            answer_vector_id, ..
        } = &mut self
        {
            *answer_vector_id = id;
        }
        self
    }

    pub fn answer_vector_id(&self) -> Option<&VectorId> {
        match self {
            Self::Answer {
                answer_vector_id, ..
            } => answer_vector_id.as_ref(),
            Self::Expiry { .. } => None,
        }
    }

    pub fn request_id(&self) -> Option<&VectorId> {
        match self {
            Self::Answer { request_id, .. } | Self::Expiry { request_id } => request_id.as_ref(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    Pending,
    Answered,
    Expired,
    Stopped,
}

/// A bounded inbox row; text, shape and answers are available only through show.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<VectorId>,
    #[serde(deserialize_with = "super::vectors::deserialize_record_run_id")]
    #[schemars(with = "VectorId")]
    pub run_id: RunId,
    /// Part that owns this record.
    pub part_id: RunId,
    pub node: NodeName,
    pub created_at: UnixTimestampMillis,
    pub expires_at: UnixTimestampMillis,
    pub state: RequestState,
}

/// Lists requests pending in current parts, ordered by logical run and request ID.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxListParams {
    /// Opt into per-request rows for running and suspended parts. Omission preserves the v1 list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_request_ids: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<RunId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::checkpoints::deserialize_page_limit"
    )]
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<u32>,
}
impl InboxListParams {
    pub fn validate(&self) -> Result<(), super::NativeV2RunValueError> {
        super::checkpoints::validate_page_limit(self.limit.unwrap_or(50))
    }
}
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxListResult {
    #[schemars(length(max = 100))]
    pub requests: Vec<InboxEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_after: Option<RunId>,
}
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxShowParams {
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<VectorId>,
}
impl InboxShowParams {
    pub fn new(run_id: RunId) -> Self {
        Self {
            run_id,
            part_id: None,
            request_id: None,
        }
    }
}
impl From<crate::RunStatusParams> for InboxShowParams {
    fn from(params: crate::RunStatusParams) -> Self {
        Self {
            run_id: params.run_id,
            part_id: params.part_id,
            request_id: None,
        }
    }
}

/// The request made by this run, including its current disposition and continuation.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxShowResult {
    pub run_id: RunId,
    /// Part that owns this record.
    pub part_id: RunId,
    pub node: NodeName,
    pub created_at: UnixTimestampMillis,
    pub request: RunRequest,
    pub state: RequestState,
    #[serde(
        default,
        rename = "successorPartId",
        skip_serializing_if = "Option::is_none"
    )]
    pub successor_run_id: Option<RunId>,
}
pub const INBOX_LIST_METHOD: &str = "inbox/list";
pub const INBOX_SHOW_METHOD: &str = "inbox/show";

impl From<InboxShowResult> for InboxEntry {
    fn from(request: InboxShowResult) -> Self {
        Self {
            request_id: Some(request.request.id.clone()),
            run_id: request.run_id,
            part_id: request.part_id,
            node: request.node,
            created_at: request.created_at,
            expires_at: request.request.expires_at,
            state: request.state,
        }
    }
}

/// Full request, including node input text, authored contract and response framing.
pub const MAX_REQUEST_RESPONSE_BYTES: usize = 3 * 1024 * 1024 + 1024;
