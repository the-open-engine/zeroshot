//! Snapshot wire records. Rust is the source of the generated schema and TypeScript.
use super::*;

record! { Expedition {
    required {
        run: String,
        title: String,
    }
    optional {
        canonical_repo_root: String,
        state: String,
        outcome: String,
        crew: Vec<CrewMember>,
        cwd: String,
        pr_url: String,
        steering: Steering,
        step: String,
        step_started: String,
        steps: Vec<(String, Option<i64>, Option<i64>)>,
        repo_root: String,
        github_url: String,
        repo_name: String,
        folders: Vec<Folder>,
        settlement: Box<Settlement>,
    }
    nullable {
        run_details: Option<RunDetails>,
        executions: Option<Vec<ExpeditionExecutionsItem>>,
    }
session checkout }}

record! { ExpeditionExecutionsItem {
   required {
       execution: String,
   }
   optional {
       step: String,
   }
   nullable {
       started: Option<String>,
   }
}}

record! { ExternalAgent {
    required {
        id: String,
        title: String,
    }
    optional {
        session_id: String,
        status: String,
        outcomes: Vec<AgentOutcome>,
        models: Vec<ExternalAgentModelsItem>,
        pr_url: String,
        action: String,
        file: String,
        file_trail: Vec<(i64, String)>,
        /// Recent file edits, oldest first: `[atMs, linesAdded, linesRemoved, fileName]`, the name empty when unknown.
        edit_trail: Vec<(i64, i64, i64, String)>,
        /// Lines the session's counted edits added, from tool arguments alone.
        lines_added: i64,
        /// Lines the session's counted edits removed, from tool arguments alone.
        lines_removed: i64,
        work_trail: Vec<(i64, String)>,
        work_path: String,
        state: String,
        posture: String,
        managed: bool,
        model: String,
        steering: Steering,
        pid: i64,
        parent_id: String,
        subagents: Vec<ExternalAgentSubagentsItem>,
        observations: Vec<ExternalAgentObservationsItem>,
        review: ExternalAgentReview,
        repo_root: String,
        github_url: String,
        routed_from: String,
        cwd: String,
        spans: Vec<Vec<i64>>,
        live: bool,
        started_at: String,
        last_active: String,
        unread: bool,
        queued_count: i64,
        harness: String,
        label: String,
        harness_style: HarnessStyle,
        harness_style_trail: Vec<(i64, HarnessStyle)>,
    }
    nullable {
    }
session checkout }}

record! { ExternalAgentModelsItem {
   required {
       model_id: String,
   }
   optional {
       name: String,
       description: String,
   }
   nullable {

   }
}}

record! { ExternalAgentSubagentsItem {
   required {
       id: String,
   }
   optional {
       label: String,
       file: String,
       folder: String,
       action: String,
   }
   nullable {

   }
}}

record! { ExternalAgentObservationsItem {
   required {
       at_ms: i64,
   }
   optional {
       state: String,
       folder: String,
       file: String,
       action: String,
       attached_to: String,
       repo_id: String,
       repo_root: String,
       harness_style: HarnessStyle,
       worktree: bool,
       branch: String,
       cwd: String,
       recent: Vec<Activity>,
       last_active: String,
       health: Vec<crate::world::health::HealthSignal>,
       steering: Steering,
       managed: bool,
   }
   nullable {
       checkout_root: Option<String>,

   }
}}

record! { ExternalAgentReview {
   required {

   }
   optional {
       base: String,
       head: String,
       files: i64,
       added: i64,
       deleted: i64,
       url: String,
       merged_head: String,
   }
   nullable {

   }
}}

record! { Steering {
   required {

   }
   optional {
       turn_active: bool,
       can_interrupt: bool,
       modes: Vec<String>,
       mode: String,
       can_send: bool,
       can_stop: bool,
       can_delete_worktree: bool,
       reason: String,
       resume_cmd: String,
       permission_mode: String,
       queued_count: i64,
       pane: String,
   }
   nullable {
       transport: Option<SteeringTransport>,
       fallback_reason: Option<String>,
   }
}}

record! { AgentOutcome {
   required {
       id: String,
       kind: AgentOutcomeKind,
       at: String,
   }
   optional {

   }
   nullable {

   }
}}

string_enum! { SteeringTransport {
    Acp => "acp",
    Cli => "cli",
}}

string_enum! { AgentOutcomeKind {
    Finished => "finished",
    Failed => "failed",
}}
