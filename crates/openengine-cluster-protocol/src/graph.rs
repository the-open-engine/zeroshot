//! Language-neutral graph syntax. These types describe graphs; they do not execute or admit them.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::de;
use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

use crate::{
    EnumLabel, FieldName, FieldPath, NodeName, NonEmptyEnumSet, NonEmptyVec, PayloadType,
    PositiveInteger,
};

mod instructions;
mod launch;
pub use launch::*;

pub use instructions::{NodeInstructions, NodeInstructionsError, MAX_NODE_INSTRUCTIONS_BYTES};
pub use crate::graph_profile::{
    GraphProfile, GraphProfileSet, GraphProfilesError, FULL_GRAPH_PROFILE, GRAPH_PROFILES,
    SINGLE_WORKER_GRAPH_PROFILE,
};

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum StableRefError {
    #[error("stable reference must have the form name@positiveVersion")]
    Malformed,
    #[error("stable reference name is invalid: {0}")]
    InvalidName(String),
    #[error("stable reference version must be a positive decimal integer")]
    InvalidVersion,
}

fn validate_stable_ref(value: &str) -> Result<(), StableRefError> {
    if value.len() > 256 {
        return Err(StableRefError::Malformed);
    }
    let (name, version) = value.rsplit_once('@').ok_or(StableRefError::Malformed)?;
    if name.is_empty()
        || !name
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
        || !name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
    {
        return Err(StableRefError::InvalidName(name.to_owned()));
    }
    if version.is_empty()
        || version.starts_with('0')
        || !version.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(StableRefError::InvalidVersion);
    }
    Ok(())
}

macro_rules! stable_ref_type {
    ($name:ident) => {
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, StableRefError> {
                let value = value.into();
                validate_stable_ref(&value)?;
                Ok(Self(value))
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl FromStr for $name {
            type Err = StableRefError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let value = String::deserialize(deserializer)?;
                Self::new(value).map_err(de::Error::custom)
            }
        }

        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }

            fn schema_name() -> Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
                json_schema!({
                    "type": "string",
                    "maxLength": 256,
                    "pattern": "^[A-Za-z_][A-Za-z0-9_.-]*@[1-9][0-9]*$"
                })
            }
        }
    };
}

stable_ref_type!(WorkerRef);
stable_ref_type!(PolicyRef);

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDefault {
    #[default]
    Deny,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PolicyBinding {
    pub policy: PolicyRef,
    pub default: PolicyDefault,
}

/// Graph-local participants and explicit publishing authority for a steering network.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SteeringNetwork {
    #[schemars(length(min = 1))]
    pub members: BTreeSet<NodeName>,
    #[serde(default)]
    pub publishers: BTreeSet<NodeName>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GraphSpec {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(
        schema_with = "crate::value::identifier_keyed_map_schema::<NodeName, SteeringNetwork>"
    )]
    pub networks: BTreeMap<NodeName, SteeringNetwork>,
    pub profile: GraphProfile,
    pub initial_input: PayloadType,
    pub policy: PolicyBinding,
    pub root: GraphNode,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "source", rename_all = "snake_case")]
pub enum DataSelector {
    State { path: FieldPath },
    Item { path: FieldPath },
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InputBinding {
    pub target: FieldPath,
    pub value: DataSelector,
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum NodeOutputChannel {
    Out,
    Signal,
    Diagnostic,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NodeOutputSelector {
    pub node: NodeName,
    pub channel: NodeOutputChannel,
    pub path: FieldPath,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WriteBinding {
    pub value: NodeOutputSelector,
    pub target: FieldPath,
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkerErrorCode {
    Timeout,
    Crash,
    Malformed,
    Refusal,
}

impl WorkerErrorCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Crash => "crash",
            Self::Malformed => "malformed",
            Self::Refusal => "refusal",
        }
    }
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ControlSource {
    Signal,
    Error,
    Group,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ControlSelector {
    pub name: NodeName,
    pub source: ControlSource,
    pub field: Option<FieldName>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum Guard {
    In {
        value: ControlSelector,
        labels: NonEmptyEnumSet,
    },
    All {
        guards: NonEmptyVec<Guard>,
    },
    Any {
        guards: NonEmptyVec<Guard>,
    },
    Not {
        guard: Box<Guard>,
    },
    KOfN {
        count: PositiveInteger,
        values: NonEmptyVec<ControlSelector>,
        labels: NonEmptyEnumSet,
    },
    KOfMap {
        count: PositiveInteger,
        value: ControlSelector,
        labels: NonEmptyEnumSet,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum Join {
    All {},
    Any {},
    Quorum { count: PositiveInteger },
    First { when: Guard },
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StepNode {
    pub name: NodeName,
    pub worker: WorkerRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<NodeInstructions>,
    pub input: PayloadType,
    pub output: PayloadType,
    pub input_bindings: Vec<InputBinding>,
    pub write_bindings: Vec<WriteBinding>,
    /// Omit to run until completion or cancellation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<PositiveInteger>,
    pub attempts: PositiveInteger,
}

/// An explicitly published workspace path. Bindings require the distinct filepath type.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum ArtifactPath {
    Literal { path: String },
    Binding { value: DataSelector },
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VerifierNode {
    /// Present only on a controller-owned Handoff or Trigger.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<Box<RunLaunch>>,
    /// Files exposed only by builtin.request.ask@1. Ordinary verifiers cannot publish.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub artifacts: BTreeMap<FieldName, ArtifactPath>,
    pub name: NodeName,
    pub worker: WorkerRef,
    pub input: PayloadType,
    pub output: PayloadType,
    pub input_bindings: Vec<InputBinding>,
    pub write_bindings: Vec<WriteBinding>,
    /// Omit to run until completion or cancellation; request ask nodes default to seven days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<PositiveInteger>,
    pub attempts: PositiveInteger,
    #[schemars(
        schema_with = "crate::value::identifier_keyed_map_schema::<FieldName, NonEmptyEnumSet>"
    )]
    pub signals: BTreeMap<FieldName, NonEmptyEnumSet>,
    pub diagnostic: PayloadType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<NodeInstructions>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SeqNode {
    pub name: NodeName,
    pub state: PayloadType,
    pub children: NonEmptyVec<GraphNode>,
    pub promoted_state_paths: Vec<FieldPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ChoiceBranch {
    pub when: Guard,
    pub node: GraphNode,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ChoiceNode {
    pub name: NodeName,
    pub state: PayloadType,
    pub branches: NonEmptyVec<ChoiceBranch>,
    pub otherwise: Option<Box<GraphNode>>,
    pub promoted_state_paths: Vec<FieldPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ParNode {
    pub name: NodeName,
    pub state: PayloadType,
    pub branches: NonEmptyVec<GraphNode>,
    pub promoted_state_paths: Vec<FieldPath>,
    pub join: Join,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LoopNode {
    pub name: NodeName,
    pub state: PayloadType,
    pub body: Box<GraphNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Guard>,
    pub max_iterations: PositiveInteger,
    /// Optional initial-input path that replaces `max_iterations` for an admitted run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_iterations_input: Option<FieldPath>,
    pub promoted_state_paths: Vec<FieldPath>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MapNode {
    pub name: NodeName,
    pub state: PayloadType,
    pub body: Box<GraphNode>,
    pub over: DataSelector,
    /// Maximum active complete item bodies. Larger inputs queue; every item runs unless authored control flow stops it.
    pub max_items: PositiveInteger,
    pub promoted_state_paths: Vec<FieldPath>,
}

/// A saved profile reference. The submitter fills the body and input schema when linking.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProfileNode {
    pub name: NodeName,
    pub profile: crate::RunProfileName,
    /// Copy fields of this profile's successful completion result into caller state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write_bindings: Vec<WriteBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Box<GraphNode>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_input: Option<PayloadType>,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SucceedNode {
    /// Files exposed only when this success terminates the outer graph.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub artifacts: BTreeMap<FieldName, ArtifactPath>,
    pub name: NodeName,
    pub output: PayloadType,
    pub bindings: Vec<InputBinding>,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct FailReason(EnumLabel);

impl FailReason {
    pub fn new(value: EnumLabel) -> Result<Self, FailReasonError> {
        if matches!(
            value.as_str(),
            "unhandled"
                | "runtime_failed"
                | "runtime_lost"
                | "environment_setup_failed"
                | "environment_startup_failed"
                | "environment_preparation_timeout"
                | "context_checkout_unavailable"
        ) {
            Err(FailReasonError)
        } else {
            Ok(Self(value))
        }
    }

    #[must_use]
    pub fn as_label(&self) -> &EnumLabel {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
#[error("fail reason is reserved for the compiler or runtime")]
pub struct FailReasonError;

impl<'de> Deserialize<'de> for FailReason {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let label = EnumLabel::deserialize(deserializer)?;
        Self::new(label).map_err(de::Error::custom)
    }
}

impl JsonSchema for FailReason {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "FailReason".into()
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "minLength": 1,
            "maxLength": 128,
            "pattern": concat!(
                "^(?!(?:unhandled|runtime_failed|runtime_lost|environment_setup_failed|",
                "environment_startup_failed|environment_preparation_timeout|context_checkout_unavailable)$)[A-Za-z_][A-Za-z0-9_.-]*$"
            )
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FailNode {
    pub name: NodeName,
    pub reason: FailReason,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum GraphNode {
    Step(StepNode),
    Verifier(VerifierNode),
    Seq(SeqNode),
    Choice(ChoiceNode),
    Par(ParNode),
    Loop(LoopNode),
    Map(MapNode),
    Profile(ProfileNode),
    Succeed(SucceedNode),
    Fail(FailNode),
}

impl GraphNode {
    #[must_use]
    pub fn name(&self) -> &NodeName {
        match self {
            Self::Step(node) => &node.name,
            Self::Verifier(node) => &node.name,
            Self::Seq(node) => &node.name,
            Self::Choice(node) => &node.name,
            Self::Par(node) => &node.name,
            Self::Loop(node) => &node.name,
            Self::Map(node) => &node.name,
            Self::Profile(node) => &node.name,
            Self::Succeed(node) => &node.name,
            Self::Fail(node) => &node.name,
        }
    }

    #[must_use]
    pub fn state(&self) -> Option<&PayloadType> {
        match self {
            Self::Seq(node) => Some(&node.state),
            Self::Choice(node) => Some(&node.state),
            Self::Par(node) => Some(&node.state),
            Self::Loop(node) => Some(&node.state),
            Self::Map(node) => Some(&node.state),
            Self::Step(_)
            | Self::Verifier(_)
            | Self::Profile(_)
            | Self::Succeed(_)
            | Self::Fail(_) => None,
        }
    }
}

#[path = "guard_truth.rs"]
mod guard_truth;
pub use guard_truth::*;
