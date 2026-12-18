//! Snapshot wire records. Rust is the source of the generated schema and TypeScript.
use super::*;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotData {
    #[serde(deserialize_with = "snapshot_version")]
    #[schemars(transform = version_one)]
    pub schema_version: u32,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub factories: Vec<Factory>,
    #[serde(default)]
    pub expeditions: Vec<Expedition>,
    #[serde(default)]
    pub expedition_timeline: Vec<Expedition>,
    #[serde(default)]
    pub external_agents: Vec<ExternalAgent>,
    #[serde(default)]
    pub external_agent_timeline: Vec<ExternalAgent>,
    #[serde(default)]
    pub relations: Vec<Relation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub workspaces: Option<Vec<WorkspaceState>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub harnesses: Option<Vec<HarnessDescriptor>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub host: Option<HostConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub host_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub markers: Option<Vec<crate::world::schema::Marker>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub marker_diagnostics: Option<SnapshotDataMarkerDiagnostics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub collisions: Option<Vec<crate::world::collisions::Collision>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub loading: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub hydrating: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub cached: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub default_focus: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub hidden_targets: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = non_null)]
    pub run_discovery: Option<RunDiscovery>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn snapshot_version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let version = u32::deserialize(d)?;
    if version != crate::world::SCHEMA_VERSION {
        return Err(serde::de::Error::custom(
            "Unsupported world snapshot version",
        ));
    }
    Ok(version)
}

fn version_one(schema: &mut schemars::Schema) {
    schema.insert("const".into(), Value::from(crate::world::SCHEMA_VERSION));
}

// Whether the last `zeroshot list` answered and the CLI can export admitted graphs. Only
// `ready` verifies that a profile without runs is idle. Absent in saved and older snapshots.
record! { RunDiscovery {
   required {
       state: RunDiscoveryState,
   }
   optional {
       reason: RunDiscoveryReason,
       since: String,
   }
   nullable {

   }
}}

string_enum! { RunDiscoveryState {
    Checking => "checking",
    Ready => "ready",
    Unavailable => "unavailable",
    Incompatible => "incompatible",
    Stale => "stale",
}}

string_enum! { RunDiscoveryReason {
    Startup => "startup",
    SpawnFailed => "spawn_failed",
    Timeout => "timeout",
    BadOutput => "bad_output",
    ExitFailed => "exit_failed",
    DefinitionMissing => "definition_missing",
    Overdue => "overdue",
}}

record! { SnapshotDataMarkerDiagnostics {
   required {
       skipped: i64,
       unmatched: i64,
   }
   optional {

   }
   nullable {

   }
}}

record! { HostConfig {
   required {

   }
    optional {
        toolbar_link: HostLink,
        local_actions: bool,
        village: bool,
    }
   nullable {

   }
}}

record! { HostLink {
   required {
       label: String,
       href: String,
   }
   optional {

   }
   nullable {

   }
}}

record! { Relation {
   required {
       from: String,
       to: String,
   }
   optional {
       from_repo_id: String,
       to_repo_id: String,
       to_slug: String,
       grade: i64,
       weight: i64,
       kind: String,
       submodule: bool,
       mutual: bool,
       submodule_paths: Vec<String>,
       forward: RelationForward,
       reverse: RelationReverse,
   }
   nullable {

   }
}}

record! { RelationForward {
   required {
       count: i64,
       files: Vec<String>,
   }
   optional {

   }
   nullable {

   }
}}

record! { RelationReverse {
   required {
       count: i64,
       files: Vec<String>,
   }
   optional {

   }
   nullable {

   }
}}
