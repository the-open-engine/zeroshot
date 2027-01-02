//! Ordered durable run vectors. List entries contain bounded fields only.
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use crate::{NodeName, RunId, UnixTimestampMillis};

/// Opaque record identity, retained unchanged across successors.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct VectorId(String);
impl JsonSchema for VectorId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "VectorId".into()
    }
    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string", "minLength": 1, "maxLength": 64,
            "pattern": "^[A-Za-z0-9_.:-]+$"
        })
    }
}
impl VectorId {
    pub fn new(value: impl Into<String>) -> Result<Self, super::NativeV2RunValueError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        {
            return Err(super::NativeV2RunValueError(
                "vector ID must contain 1 through 64 ASCII identifier characters",
            ));
        }
        Ok(Self(value))
    }
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for VectorId {
    type Error = super::NativeV2RunValueError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}
impl From<VectorId> for String {
    fn from(value: VectorId) -> Self {
        value.0
    }
}
impl std::fmt::Display for VectorId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunVector {
    pub id: VectorId,
    #[serde(deserialize_with = "deserialize_record_run_id")]
    #[schemars(with = "VectorId")]
    pub run_id: RunId,
    pub created_at: UnixTimestampMillis,
    #[serde(flatten)]
    pub content: RunVectorContent,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum RunVectorContent {
    Steer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<NodeName>,
        #[schemars(with = "crate::NodeInstructions")]
        text: String,
        #[serde(default)]
        mode: super::SteeringMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        network: Option<super::NetworkSteer>,
    },
    SteerReceipt {
        #[serde(rename = "steerId")]
        steer_id: VectorId,
        conversation: String,
        execution: crate::ExecutionRef,
        #[serde(rename = "nodeInstance")]
        node_instance: u64,
    },
    Request {
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        artifacts: crate::PublishedFiles,
        node: NodeName,
        text: String,
        /// Immutable selections captured before request publication.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        values: std::collections::BTreeMap<crate::FieldName, serde_json::Value>,
        signals: std::collections::BTreeMap<crate::FieldName, crate::NonEmptyEnumSet>,
        output: crate::PayloadType,
        #[serde(rename = "expiresAt")]
        expires_at: UnixTimestampMillis,
    },
    Answer {
        #[serde(rename = "requestId")]
        request_id: VectorId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<crate::RequestAnswer>,
        /// Original public JSON is unavailable in this legacy record.
        #[serde(
            default,
            rename = "answerUnavailable",
            skip_serializing_if = "std::ops::Not::not"
        )]
        answer_unavailable: bool,
        #[serde(
            default,
            rename = "answeredBy",
            skip_serializing_if = "Option::is_none"
        )]
        answered_by: Option<crate::AnsweredBy>,
        #[serde(
            default,
            rename = "answeredAt",
            skip_serializing_if = "Option::is_none"
        )]
        answered_at: Option<UnixTimestampMillis>,
    },
    Expiry {
        #[serde(rename = "requestId")]
        request_id: VectorId,
    },
    SuspendRequest {},
    Suspension {
        reason: VectorSuspensionReason,
        node: NodeName,
    },
    Continuation {
        /// Exact surviving public history boundary on an accepted rewind. Omitted for append.
        #[doc(hidden)]
        #[serde(skip)]
        #[schemars(skip)]
        history_through: Option<crate::Cursor>,
        /// Present when the operator explicitly rewound to a named checkpoint.
        #[serde(
            default,
            rename = "checkpointId",
            skip_serializing_if = "Option::is_none"
        )]
        checkpoint_id: Option<super::CheckpointId>,
        #[doc(hidden)]
        #[serde(skip, default = "crate::private_run_id")]
        #[schemars(skip)]
        resumed_from: RunId,
    },
    Wait {
        node: NodeName,
        #[serde(rename = "dueAt")]
        due_at: UnixTimestampMillis,
    },
}

impl RunVectorContent {
    /// Public answer events carry the same immutable receipt as named request detail.
    pub fn validate_receipt(&self) -> Result<(), &'static str> {
        if let Self::Answer {
            answer,
            answer_unavailable,
            answered_by,
            answered_at,
            ..
        } = self
        {
            let Some(actor) = answered_by else {
                return Err("answer event omitted the accepted answer receipt");
            };
            actor.validate()?;
            if (answer.is_none() != *answer_unavailable)
                || (*answer_unavailable && actor.kind != crate::AnswererKind::Unknown)
            {
                return Err("answer event omitted the accepted answer receipt");
            }
            if actor.kind != crate::AnswererKind::Unknown && answered_at.is_none() {
                return Err("answer event omitted the acceptance time");
            }
        }
        Ok(())
    }
}

#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunVectorsParams {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub part_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<VectorId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::checkpoints::deserialize_page_limit"
    )]
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<u32>,
}
impl RunVectorsParams {
    /// Read the first page of run vectors.
    pub fn new(run_id: RunId) -> Self {
        Self {
            run_id,
            part_id: None,
            after: None,
            limit: None,
        }
    }

    pub fn validate(&self) -> Result<(), super::NativeV2RunValueError> {
        super::checkpoints::validate_page_limit(self.limit.unwrap_or(50))
    }
}

#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunVectorsResult {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    #[schemars(length(max = 100))]
    pub vectors: Vec<RunVectorSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_after: Option<VectorId>,
}

#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunVectorParams {
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip)]
    #[schemars(skip)]
    pub part_id: Option<RunId>,
    pub id: VectorId,
}

impl RunVectorParams {
    /// Read a named vector in a run.
    pub fn new(run_id: RunId, id: VectorId) -> Self {
        Self {
            run_id,
            part_id: None,
            id,
        }
    }
}

/// Full vector content. Kept separate from page response bounds.
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunVectorResult {
    pub id: VectorId,
    #[serde(deserialize_with = "deserialize_record_run_id")]
    #[schemars(with = "VectorId")]
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    pub created_at: UnixTimestampMillis,
    #[serde(flatten)]
    pub content: RunVectorContent,
}

impl From<RunVector> for RunVectorResult {
    fn from(vector: RunVector) -> Self {
        Self {
            id: vector.id,
            run_id: vector.run_id.clone(),
            part_id: vector.run_id,
            created_at: vector.created_at,
            content: vector.content,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorSuspensionReason {
    Handoff,
    Inbox,
    Command,
    Wait,
    Request,
}

/// Independent bound for a full entry response, including one ledger event and framing.
pub const MAX_VECTOR_RESPONSE_BYTES: usize = super::MAX_REQUEST_RESPONSE_BYTES;

pub(super) fn deserialize_record_run_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<RunId, D::Error> {
    let value = String::deserialize(deserializer)?;
    VectorId::new(value.clone()).map_err(serde::de::Error::custom)?;
    Ok(RunId::new(value))
}

impl RunVector {
    pub fn validate(&self) -> Result<(), super::NativeV2RunValueError> {
        validate_vector(&self.run_id, &self.content)
    }
}

impl RunVectorResult {
    pub fn validate(&self) -> Result<(), super::NativeV2RunValueError> {
        VectorId::new(self.part_id.as_str())?;
        validate_vector(&self.run_id, &self.content)
    }
}

fn validate_vector(
    run_id: &RunId,
    content: &RunVectorContent,
) -> Result<(), super::NativeV2RunValueError> {
    VectorId::new(run_id.as_str())?;
    if let RunVectorContent::Steer {
        text,
        node,
        network,
        ..
    } = content
    {
        if node.is_some() && network.is_some() {
            return Err(super::NativeV2RunValueError(
                "node and network steering cannot be combined",
            ));
        }
        super::validate_steer(text)
            .map_err(|_| super::NativeV2RunValueError("invalid steer text"))?;
        if let Some(network) = network {
            network.validate()?;
        }
    }
    if let RunVectorContent::Continuation { resumed_from, .. } = content {
        VectorId::new(resumed_from.as_str())?;
    }
    Ok(())
}

/// Bounded list projection. Full text, schemas and answers require run/vector.
#[derive(Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunVectorSummary {
    pub id: VectorId,
    #[serde(deserialize_with = "deserialize_record_run_id")]
    #[schemars(with = "VectorId")]
    pub run_id: RunId,
    /// Host-only execution routing; never part of the public run contract.
    #[doc(hidden)]
    #[serde(skip, default = "crate::private_run_id")]
    #[schemars(skip)]
    pub part_id: RunId,
    pub created_at: UnixTimestampMillis,
    #[serde(flatten)]
    pub content: RunVectorSummaryContent,
}
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum RunVectorSummaryContent {
    Steer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<NodeName>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        network: Option<super::NetworkSteer>,
        #[serde(rename = "textBytes")]
        text_bytes: usize,
        #[serde(default)]
        mode: super::SteeringMode,
    },
    SteerReceipt {
        #[serde(rename = "steerId")]
        steer_id: VectorId,
        execution: crate::ExecutionRef,
    },
    SuspendRequest {},
    Suspension {
        reason: VectorSuspensionReason,
        node: NodeName,
    },
    Continuation {
        /// Present when the operator explicitly rewound to a named checkpoint.
        #[serde(
            default,
            rename = "checkpointId",
            skip_serializing_if = "Option::is_none"
        )]
        checkpoint_id: Option<super::CheckpointId>,
        #[doc(hidden)]
        #[serde(skip, default = "crate::private_run_id")]
        #[schemars(skip)]
        resumed_from: RunId,
    },
    Wait {
        node: NodeName,
        #[serde(rename = "dueAt")]
        due_at: UnixTimestampMillis,
    },
    Request {
        node: NodeName,
        #[serde(rename = "expiresAt")]
        expires_at: UnixTimestampMillis,
    },
    Answer {
        #[serde(rename = "requestId")]
        request_id: VectorId,
    },
    Expiry {
        #[serde(rename = "requestId")]
        request_id: VectorId,
    },
}
impl From<RunVector> for RunVectorSummary {
    fn from(vector: RunVector) -> Self {
        RunVectorResult::from(vector).into()
    }
}
impl From<RunVectorResult> for RunVectorSummary {
    fn from(vector: RunVectorResult) -> Self {
        let content = match vector.content {
            RunVectorContent::Steer {
                node,
                text,
                mode,
                network,
            } => RunVectorSummaryContent::Steer {
                node,
                text_bytes: text.len(),
                mode,
                network,
            },
            RunVectorContent::SteerReceipt {
                steer_id,
                execution,
                ..
            } => RunVectorSummaryContent::SteerReceipt {
                steer_id,
                execution,
            },
            RunVectorContent::SuspendRequest {} => RunVectorSummaryContent::SuspendRequest {},
            RunVectorContent::Suspension { reason, node } => {
                RunVectorSummaryContent::Suspension { reason, node }
            }
            RunVectorContent::Continuation {
                resumed_from,
                checkpoint_id,
                ..
            } => RunVectorSummaryContent::Continuation {
                resumed_from,
                checkpoint_id,
            },
            RunVectorContent::Wait { node, due_at } => {
                RunVectorSummaryContent::Wait { node, due_at }
            }
            RunVectorContent::Request {
                node, expires_at, ..
            } => RunVectorSummaryContent::Request { node, expires_at },
            RunVectorContent::Answer { request_id, .. } => {
                RunVectorSummaryContent::Answer { request_id }
            }
            RunVectorContent::Expiry { request_id } => {
                RunVectorSummaryContent::Expiry { request_id }
            }
        };
        Self {
            id: vector.id,
            run_id: vector.run_id,
            part_id: vector.part_id,
            created_at: vector.created_at,
            content,
        }
    }
}
