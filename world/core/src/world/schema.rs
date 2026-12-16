//! Source of the snapshot wire contract. Generate with the `snapshot_contract` example.
pub use super::sources::markers::{Marker, MarkerSeverity};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

// Optional non-null fields omit None on output. Nullable fields additionally retain explicit null,
// notably checkoutRoot, where null means there is no usable checkout rather than a legacy fallback.
macro_rules! record {
    ($name:ident { required { $($required:tt)* } optional { $($optional:tt)* }
        nullable { $($nullable:tt)* } session $($rest:ident)* }) => {
        record! { $name { required { $($required)* } optional {
            $($optional)*
            repo_id: String, attached_to: String, folder: String, started: String,
            ended: String, ended_at: String, recent: Vec<Activity>,
            health: Vec<crate::world::health::HealthSignal>,
        } nullable { $($nullable)* started_ms: Option<i64>, ended_ms: Option<i64>, } $($rest)* } }
    };
    ($name:ident { required { $($required:tt)* } optional { $($optional:tt)* }
        nullable { $($nullable:tt)* } checkout $($rest:ident)* }) => {
        record! { $name { required { $($required)* } optional {
            $($optional)* branch: String, worktree: bool, upstream_known: bool,
            pr_status: String, pull_requests: Vec<PullRequest>,
        } nullable { $($nullable)* checkout_root: Option<String>, dirty: Option<bool>,
            unpushed: Option<bool>, ahead: Option<i64>, } $($rest)* } }
    };
    ($name:ident { required { $($req:ident: $rt:ty,)* }
        optional { $($(#[$attr:meta])* $opt:ident: $ot:ty,)* } nullable { $($null:ident: $nt:ty,)* } }) => {
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase")]
        pub struct $name {
            $(#[serde(default)] pub $req: $rt,)*
            $( $(#[$attr])* #[serde(default, skip_serializing_if = "Option::is_none")]
              #[schemars(transform = non_null)] pub $opt: Option<$ot>,)*
            $(#[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
              pub $null: Option<$nt>,)*
            #[serde(flatten)]
            pub extra: Map<String, Value>,
        }
    };
}
macro_rules! string_enum {
    ($name:ident { $first:ident => $first_value:literal, $($variant:ident => $value:literal,)* }) => {
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
        pub enum $name {
            #[default] #[serde(rename = $first_value)] $first,
            $(#[serde(rename = $value)] $variant,)*
        }
    };
}
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

mod activity;
mod agents;
mod details;
mod factory;
pub mod generate;
mod imports;
mod pipeline;
mod public;
mod snapshot;
mod support;
pub use activity::*;
pub use agents::*;
pub use details::*;
pub use factory::*;
pub use pipeline::*;
pub use snapshot::*;
pub use support::*;

pub type WorldSnapshot = SnapshotData;
pub type FactoryEntry = Factory;
pub type SettlementSummary = Settlement;
pub type ExpeditionEntry = Expedition;
pub type ExternalAgentEntry = ExternalAgent;
pub type LaneEntry = Lane;
pub type WorkerEntry = CrewMember;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkinEntry {
    pub id: String,
    pub url: String,
    pub builtin: bool,
}

impl Factory {
    pub fn is_error(&self) -> bool {
        self.error.is_some()
    }
}
impl SnapshotData {
    pub fn has_errors(&self) -> bool {
        self.factories.iter().any(Factory::is_error)
    }
    pub fn from_value(value: Value) -> serde_json::Result<Self> {
        serde_path_to_error::deserialize(value).map_err(serde::de::Error::custom)
    }
    pub fn to_value(&self) -> Value {
        value(self)
    }
    pub fn publish_typed(self) -> serde_json::Result<(Self, Vec<u8>)> {
        if self.schema_version != super::SCHEMA_VERSION {
            return Err(serde::ser::Error::custom(
                "Unsupported world snapshot version",
            ));
        }
        serde_json::to_vec(&self).map(|bytes| (self, bytes))
    }
    /// The one gate to the wire for the CLI and server: bytes exist only for a conforming snapshot.
    pub fn publish(value: Value) -> serde_json::Result<(Self, Vec<u8>)> {
        let typed = Self::from_value(value)?;
        typed.publish_typed()
    }
}
/// Serialize records at a JSON API or a legacy provider adapter boundary.
pub(crate) fn value(record: impl Serialize) -> Value {
    serde_json::to_value(record).unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum FlowNode {
    Node {
        name: String,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Seq {
        items: Vec<FlowNode>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Par {
        branches: Vec<FlowNode>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Loop {
        body: Box<FlowNode>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schemars(transform = non_null)]
        name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schemars(transform = non_null)]
        max: Option<i64>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Branch {
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schemars(transform = non_null)]
        main: Option<Box<FlowNode>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schemars(transform = non_null)]
        alts: Option<Vec<FlowNode>>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
}
pub type StepSpan = (String, Option<i64>, Option<i64>);

// Option::None is omitted by serde on these fields, so null is not an output value.
pub(crate) fn non_null(schema: &mut schemars::Schema) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if let Some(Value::Array(types)) = object.get_mut("type") {
        types.retain(|t| t != "null");
        if types.len() == 1 {
            let only = types[0].clone();
            object.insert("type".into(), only);
        }
    }
    if let Some(Value::Array(variants)) = object.get_mut("anyOf") {
        variants.retain(|v| v["type"] != "null");
        if variants.len() == 1 {
            let variant = variants.remove(0);
            object.remove("anyOf");
            object.extend(variant.as_object().cloned().unwrap_or_default());
        }
    }
}

pub(crate) fn field<T: serde::de::DeserializeOwned>(value: &Value) -> Option<T> {
    if value.is_null() {
        None
    } else {
        // Producer fields can come from agent transcripts; a mismatched one is omitted.
        serde_json::from_value(value.clone()).ok()
    }
}

mod village;
