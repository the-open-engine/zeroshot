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
    /// Exact prepared input fields other than text. Filepath values grant no file access.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<FieldName, serde_json::Value>,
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

/// Answer-time label attested by the authenticating host, never supplied in an answer.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AnsweredBy {
    /// Open identifier. Readers display unfamiliar kinds using the supplied label.
    #[schemars(with = "String")]
    pub kind: AnswererKind,
    /// Stable identity within this kind. A run uses its original logical run ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub display_name: crate::RunLaunchName,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswererKind {
    Person,
    Service,
    Run,
    Unknown,
    #[serde(untagged)]
    Other(String),
}

impl AnsweredBy {
    pub(super) fn validate(&self) -> Result<(), &'static str> {
        if self.id.as_ref().is_some_and(|id| id.trim().is_empty())
            || match &self.kind {
                AnswererKind::Run => self.id.is_none(),
                AnswererKind::Unknown => self.id.is_some(),
                AnswererKind::Other(kind) => kind.trim().is_empty(),
                _ => false,
            }
        {
            return Err("invalid answerer identity");
        }
        Ok(())
    }

    pub fn unknown() -> Self {
        Self {
            kind: AnswererKind::Unknown,
            id: None,
            display_name: crate::RunLaunchName::new("Answerer unknown").expect("static label"),
        }
    }

    pub fn local() -> Self {
        Self {
            kind: AnswererKind::Unknown,
            id: None,
            display_name: crate::RunLaunchName::new("Unidentified local caller")
                .expect("static label"),
        }
    }
}

/// Private acceptance context carried only by controller bootstrap and retained recovery data.
/// Public mutation inputs use `RunResumeFrom`, which cannot carry attribution.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AcceptedRequestAnswer {
    pub answer: RequestAnswer,
    pub answered_by: AnsweredBy,
    pub answered_at: UnixTimestampMillis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// Host-only actor authority. Deliberately absent from public request schemas and encoders.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedAnswerActor {
    pub answered_by: AnsweredBy,
    pub subject: String,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        accepted: Option<Box<AcceptedRequestAnswer>>,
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
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxEntry {
    pub request_id: VectorId,
    #[serde(deserialize_with = "super::vectors::deserialize_record_run_id")]
    #[schemars(with = "VectorId")]
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    pub node: NodeName,
    pub created_at: UnixTimestampMillis,
    pub expires_at: UnixTimestampMillis,
    pub state: RequestState,
}

/// Lists pending requests, ordered by run ID and request ID.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxListParams {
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
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxShowParams {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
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
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InboxShowResult {
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub answer_subject: Option<String>,
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    pub node: NodeName,
    pub created_at: UnixTimestampMillis,
    pub request: RunRequest,
    pub state: RequestState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<RequestAnswer>,
    /// Legacy acceptance is known, but the original public value cannot be reconstructed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answer_unavailable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<AnsweredBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<UnixTimestampMillis>,
    #[serde(
        default,
        rename = "successorPartId",
        skip_serializing_if = "Option::is_none"
    )]
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub successor_run_id: Option<RunId>,
}
impl InboxShowResult {
    /// Bind a detail response to the requested run and, when supplied, question.
    pub fn validate_selection(&self, params: &InboxShowParams) -> Result<(), &'static str> {
        if self.run_id != params.run_id
            || params
                .request_id
                .as_ref()
                .is_some_and(|id| id != &self.request.id)
        {
            return Err("inbox response does not match the requested run and question");
        }
        self.validate_receipt()
    }

    /// Public readers require a complete winning value and explicit identity evidence.
    /// Legacy unknown attribution may also have an unknown acceptance time.
    pub fn validate_receipt(&self) -> Result<(), &'static str> {
        if self.state == RequestState::Answered {
            let Some(actor) = &self.answered_by else {
                return Err("answered request omitted the accepted answer receipt");
            };
            actor.validate()?;
            if (self.answer.is_none() != self.answer_unavailable)
                || (self.answer_unavailable && actor.kind != AnswererKind::Unknown)
                || (actor.kind != AnswererKind::Unknown && self.answered_at.is_none())
            {
                return Err("answered request omitted the accepted answer receipt");
            }
        } else if self.answer.is_some()
            || self.answer_unavailable
            || self.answered_by.is_some()
            || self.answered_at.is_some()
        {
            return Err("unanswered request contains an accepted answer receipt");
        }
        Ok(())
    }
}
pub const INBOX_LIST_METHOD: &str = "inbox/list";
pub const INBOX_SHOW_METHOD: &str = "inbox/show";

impl From<InboxShowResult> for InboxEntry {
    fn from(request: InboxShowResult) -> Self {
        Self {
            request_id: request.request.id.clone(),
            run_id: request.run_id,
            part_id: request.part_id,
            node: request.node,
            created_at: request.created_at,
            expires_at: request.request.expires_at,
            state: request.state,
        }
    }
}

/// Existing declaration storage bound, independent of accepted answer readback.
pub const MAX_REQUEST_DECLARATION_BYTES: usize = 3 * 1024 * 1024;
/// Full declaration, a separately bounded accepted answer, attribution and response framing.
pub const MAX_REQUEST_RESPONSE_BYTES: usize = MAX_REQUEST_DECLARATION_BYTES + 1024 * 1024 + 4096;
