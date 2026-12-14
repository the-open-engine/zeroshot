//! Snapshot wire records. Rust is the source of the generated schema and TypeScript.
use super::*;

record! { SnapshotData {
   required {
       at: String,
       factories: Vec<Factory>,
       expeditions: Vec<Expedition>,
       expedition_timeline: Vec<Expedition>,
       external_agents: Vec<ExternalAgent>,
       external_agent_timeline: Vec<ExternalAgent>,
       relations: Vec<Relation>,
   }
   optional {
       harnesses: Vec<HarnessDescriptor>,
       #[schemars(range(min = 1, max = 1))]
       schema_version: u32,
       host: HostConfig,
       host_revision: u64,
       markers: Vec<crate::world::schema::Marker>,
       marker_diagnostics: SnapshotDataMarkerDiagnostics,
       collisions: Vec<crate::world::collisions::Collision>,
       loading: bool,
       hydrating: bool,
       cached: bool,
       default_focus: usize,
       hidden_targets: Vec<String>,
       run_discovery: RunDiscovery,
   }
   nullable {

   }
}}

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
       chat: bool,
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
