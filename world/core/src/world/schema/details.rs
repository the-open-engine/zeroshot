//! Snapshot wire records. Rust is the source of the generated schema and TypeScript.
use super::*;

record! { RunDetails {
   required {
       nodes: Vec<RunDetailsNodesItem>,
       executions: Vec<RunExecution>,
       complete: bool,
   }
   optional {
       graph_id: String,
       topology_id: String,
       factory_id: String,
       source: RunSource,
       observations: Vec<RunObservation>,
       waiting_reason: String,
       suspension_reason: String,
       has_request: bool,
       allowed_actions: Vec<HostedRunAction>,
       issue_number: String,
       active: Vec<RunDetailsActiveItem>,
       unavailable: bool,
       truncated: bool,
       graph_truncated: bool,
       phase: String,
       ended_at: i64,
       result: RunDetailsResult,
       delivery: RunDetailsDelivery,
   }
   nullable {

   }
}}

string_enum! { RunSource {
    Hosted => "hosted",
}}

record! { RunObservation {
   required {
       at: i64,
       phase: String,
   }
   optional {
       has_request: bool,
       waiting_reason: String,
       suspension_reason: String,
       active: Vec<RunDetailsActiveItem>,
   }
   nullable {}
}}

string_enum! { HostedRunAction {
    Steer => "steer",
    Answer => "answer",
    Stop => "stop",
    Resume => "resume",
}}

record! { RunDetailsNodesItem {
   required {
       name: String,
       kind: String,
       stage: i64,
   }
   optional {
       model: String,
   }
   nullable {

   }
}}

record! { RunDetailsActiveItem {
   required {
       node: String,
   }
   optional {
       execution_id: String,
       worker_id: String,
       model: String,
   }
   nullable {

   }
}}

record! { RunDetailsResult {
   required {

   }
   optional {
       status: String,
       reason: String,
   }
   nullable {

   }
}}

record! { RunDetailsDelivery {
   required {

   }
   optional {
       url: String,
       pull_request_url: String,
       links: RunDetailsDeliveryLinks,
       mode: String,
   }
   nullable {

   }
}}

record! { RunDetailsDeliveryLinks {
   required {

   }
   optional {
       url: String,
   }
   nullable {

   }
}}

record! { RunExecution {
   required {
       id: String,
       node: String,
       instance: String,
       attempt: i64,
       state: RunExecutionState,
   }
   optional {
       map_indices: Vec<i64>,
       started_at: i64,
       ended_at: i64,
       outcome: RunExecutionOutcome,
   }
   nullable {

   }
}}

record! { RunExecutionOutcome {
   required {

   }
   optional {
       status: String,
       signals: std::collections::BTreeMap<String, String>,
       feedback: String,
       feedback_truncated: bool,
       output: String,
       output_truncated: bool,
       artifacts: Vec<RunArtifact>,
       artifacts_truncated: bool,
   }
   nullable {

   }
}}

record! { RunArtifact {
   required {

   }
   optional {
       name: String,
       kind: String,
       path: String,
       url: String,
   }
   nullable {

   }
}}

string_enum! { RunExecutionState {
    Running => "running",
    Completed => "completed",
    Voided => "voided",
}}

record! { GraphProfile {
    required {
        name: String,
        graph_id: String,
        nodes: Vec<RunDetailsNodesItem>,
        edges: Vec<GraphEdge>,
    }
    optional {
        topology_id: String,
        factory_id: String,
        can_start: bool,
    }
    nullable {}
}}

record! { GraphEdge {
    required {
        from: String,
        to: String,
    }
    optional {
        r#loop: bool,
    }
    nullable {}
}}
