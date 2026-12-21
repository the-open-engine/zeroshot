//! Snapshot wire records. Rust is the source of the generated schema and TypeScript.
use super::*;

record! { Factory {
    required {
        factory: String,
    }
    optional {
        display_name: String,
        auto: bool,
        last_agent_activity_at: String,
        repo_id: String,
        active: bool,
        kind: String,
        repo_root: String,
        base_branch: String,
        web_url: String,
        error: String,
        targets: Vec<String>,
        settlement: Box<Settlement>,
        folders: Vec<Folder>,
        roster: Vec<CrewMember>,
        lanes: Vec<Lane>,
        graph: FlowNode,
        graph_profiles: Vec<GraphProfile>,
        work_source: String,
        run_timeline: Vec<Run>,
        ledger_timeline: Vec<WorkItem>,
        change_timeline: Vec<Change>,
        queue_timeline: Vec<WorkItem>,
        epic_timeline: Vec<WorkItem>,
        alert_timeline: Vec<WorkItem>,
        changes: Vec<Change>,
        history: Vec<WorkItem>,
        categories: Vec<Category>,
        history_total: i64,
        delivered_total: i64,
        jobs_last24h: i64,
        delivered_last24h: i64,
        kept_changes: i64,
        stall_config: FactoryStallConfig,
        paused: bool,
        last_run_failed: bool,
        epics: Vec<WorkItem>,
        owner_alerts: Vec<WorkItem>,
        triggers: FactoryTriggers,
        branches: Vec<BranchStatus>,
        can_start: bool,
        connections: Connections,
    }
    nullable {
        diff: Option<Diff>,
        operations: Option<Operations>,
        last_delivery: Option<String>,
        change_under_evaluation: Option<String>,
        stalled: Option<String>,
        waiting: Option<Vec<WorkItem>>,
        pipeline: Option<RepoPipelineData>,
    }
checkout }}

record! { FactoryStallConfig {
   required {
       hours: f64,
       min_jobs: i64,
   }
   optional {

   }
   nullable {

   }
}}

record! { FactoryTriggers {
   required {

   }
   optional {
       last_triggered_at: String,
   }
   nullable {

   }
}}

record! { Settlement {
   required {

   }
   optional {
       r#ref: String,
       history_complete: bool,
       loc_complete: bool,
       head: String,
       total_commits: i64,
       total_loc: i64,
       first_at: String,
       last_at: String,
       stack: String,
       stacks: Vec<String>,
       timeline: Vec<Frame>,
       historical_folders: Vec<Folder>,
       commit_days: Vec<i64>,
   }
   nullable {
       release_replay: Option<ReleaseReplay>,
   }
}}

record! { ReleaseReplay {
   required {
       previous_tag: String,
       latest_tag: String,
       previous_commit: String,
       latest_commit: String,
       commits: Vec<ReleaseReplayCommitsItem>,
       settlement: Box<Settlement>,
       folders: Vec<Folder>,
   }
   optional {

   }
   nullable {

   }
}}

record! { ReleaseReplayCommitsItem {
   required {
       sha: String,
       at: String,
   }
   optional {

   }
   nullable {

   }
}}

record! { Folder {
   required {
       name: String,
   }
   optional {
       loc: i64,
       files: i64,
       commits: i64,
       commits7d: i64,
       stack: String,
       children: Vec<FolderChildrenItem>,
       child_history: Vec<FolderChildSample>,
       recent_commits: Vec<FolderRecentCommitsItem>,
   }
   nullable {

   }
}}

record! { FolderChildSample {
   required {
       total: i64,
       children: Vec<FolderChildrenItem>,
   }
   optional {}
   nullable {}
}}

record! { FolderChildrenItem {
   required {
       name: String,
       path: String,
       loc: i64,
       files: i64,
   }
   optional {
       stack: String,
   }
   nullable {

   }
}}

record! { FolderRecentCommitsItem {
   required {
       at: String,
       subject: String,
       author: String,
       sha: String,
   }
   optional {

   }
   nullable {

   }
}}

record! { Frame {
   required {
       at: String,
       total: i64,
   }
   optional {
       total_loc: i64,
       folders: std::collections::BTreeMap<String, i64>,
       folder_loc: std::collections::BTreeMap<String, i64>,
       folder_files: std::collections::BTreeMap<String, i64>,
   }
   nullable {

   }
}}
