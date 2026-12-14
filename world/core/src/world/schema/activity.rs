//! Snapshot wire records. Rust is the source of the generated schema and TypeScript.
use super::*;

record! { Activity {
   required {
       at: String,
       kind: String,
       text: String,
   }
   optional {
       edit_paths: Vec<String>,
       folder: String,
       step: String,
   }
   nullable {

   }
}}

record! { CrewMember {
   required {
       step: String,
   }
   optional {
       worker_id: String,
       execution_id: String,
       kind: String,
       graph_kind: String,
       model: String,
       stage: i64,
       active: bool,
       recent: Vec<Activity>,
       health: Vec<crate::world::health::HealthSignal>,
   }
   nullable {
       parallel: Option<String>,
       started: Option<String>,
       last_seen: Option<String>,
       folder: Option<String>,
   }
}}

record! { Diff {
   required {

   }
   optional {
       folders: Vec<String>,
       folder_stats: Vec<FolderStat>,
       files: i64,
       branch: String,
       top_files: Vec<DiffTopFilesItem>,
       added: i64,
       deleted: i64,
   }
   nullable {

   }
}}

record! { DiffTopFilesItem {
   required {
       path: String,
       added: i64,
       deleted: i64,
   }
   optional {

   }
   nullable {

   }
}}

record! { FolderStat {
   required {
       name: String,
       files: i64,
       added: i64,
       deleted: i64,
   }
   optional {

   }
   nullable {

   }
}}

record! { Run {
   required {
       id: String,
   }
   optional {
       lane: String,
       title: String,
       job_title: String,
       category: String,
       steps: RunSteps,
       step_spans: Vec<(String, Option<i64>, Option<i64>)>,
       folders: Vec<String>,
       outcome: String,
       state: String,
       trail: Vec<RunTrailItem>,
       action: RunAction,
   }
   nullable {
       started: Option<String>,
       ended: Option<String>,
       finished: Option<String>,
       started_ms: Option<i64>,
       ended_ms: Option<i64>,
   }
}}

record! { RunTrailItem {
   required {
       step: String,
       at: RunTrailItemAt,
   }
   optional {

   }
   nullable {

   }
}}

record! { RunAction {
   required {
       at: String,
       step: String,
       text: String,
   }
   optional {

   }
   nullable {

   }
}}

record! { Lane {
    required {
        lane: String,
        state: Option<String>,
    }
    optional {
        checkout: String,
        repo_root: String,
        pr_url: String,
        crew: Vec<CrewMember>,
        recent: Vec<Activity>,
        health: Vec<crate::world::health::HealthSignal>,
    }
    nullable {
        run: Option<String>,
        title: Option<String>,
        started: Option<String>,
        ended: Option<String>,
        step: Option<String>,
        diff: Option<Diff>,
        checkpoints: Option<LaneCheckpoints>,
        job: Option<LaneJob>,
    }
checkout }}

record! { LaneCheckpoints {
   required {

   }
   optional {
       loop_iteration: i64,
       visited: Vec<String>,
       loop_iterations: Vec<i64>,
   }
   nullable {

   }
}}

record! { LaneJob {
   required {

   }
   optional {
       title: String,
       category: String,
       kind: String,
   }
   nullable {

   }
}}

record! { Job {
   required {
       id: String,
   }
   optional {
       state: String,
       scheduled: String,
       started: String,
       runs: Vec<Run>,
   }
   nullable {
       finished: Option<String>,
       scheduled_ms: Option<i64>,
       started_ms: Option<i64>,
       finished_ms: Option<i64>,
   }
}}

record! { Workflow {
   required {
       name: String,
       jobs: Vec<Job>,
   }
   optional {
       state: String,
       active: i64,
   }
   nullable {

   }
}}

record! { Operations {
   required {
       workflows: Vec<Workflow>,
   }
   optional {
       error: String,
   }
   nullable {

   }
}}

record! { WorkItem {
   required {

   }
   optional {
       priority_rank: i64,
       id: String,
       number: i64,
       title: String,
       priority: String,
       category: String,
       milestone: String,
       kind: String,
       summary: String,
       link: String,
       status: String,
       delivered: bool,
       bad: bool,
       open: i64,
       closed: i64,
       at: String,
       started: String,
       created_at: String,
       closed_at: String,
   }
   nullable {
       at_ms: Option<i64>,
       started_ms: Option<i64>,
       created_ms: Option<i64>,
       closed_ms: Option<i64>,
   }
}}

record! { Category {
   required {
       name: String,
       total: i64,
       delivered: i64,
       bad: i64,
   }
   optional {

   }
   nullable {

   }
}}

record! { Change {
   required {
       proposal: String,
   }
   optional {
       reason: String,
       status: String,
       at: String,
       applied_at: String,
       resolved_at: String,
   }
   nullable {
       applied_ms: Option<i64>,
       resolved_ms: Option<i64>,
   }
}}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum RunSteps {
    V0(Vec<String>),
    V1(Vec<(String, Option<i64>, Option<i64>)>),
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum RunTrailItemAt {
    V0(String),
    V1(i64),
}

impl Default for RunTrailItemAt {
    fn default() -> Self {
        Self::V0(String::new())
    }
}
