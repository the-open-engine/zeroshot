//! Snapshot wire records. Rust is the source of the generated schema and TypeScript.
use super::*;

record! { RepoPipelineData {
   required {

   }
   optional {
       state: String,
       main_ci: RepoPipelineDataMainCi,
       default_branch: String,
       pull_requests: Vec<RichPullRequest>,
       merge_queue: Vec<MergeQueueEntry>,
       backlog: RepoPipelineDataBacklog,
       recent_failures: Vec<RecentFailure>,
   }
   nullable {
       release: Option<RepoRelease>,
   }
}}

record! { RepoPipelineDataBacklog {
   required {

   }
   optional {
       total: i64,
       items: Vec<BacklogItem>,
   }
   nullable {

   }
}}

record! { RichPullRequest {
   required {
       number: i64,
       url: String,
       branch: String,
       ci: RichPullRequestCi,
   }
   optional {
       is_draft: bool,
       title: String,
       head: String,
       revision: String,
       checks: Vec<PullRequestCheck>,
   }
   nullable {
       review_decision: Option<String>,
       merge_state: Option<String>,
       updated_at: Option<String>,
   }
}}

// One normalized status check: `state` is `failing`, `passing` or `running`.
record! { PullRequestCheck {
   required {

   }
   optional {
       name: String,
       state: String,
       url: String,
   }
   nullable {

   }
}}

record! { PullRequest {
   required {
       number: i64,
       url: String,
       branch: String,
       ci: PullRequestCi,
   }
   optional {
       title: String,
       head: String,
       revision: String,
   }
   nullable {

   }
}}

record! { BranchStatus {
    required {

    }
    optional {
    }
    nullable {
    }
checkout }}

record! { BacklogItem {
   required {
       number: i64,
   }
   optional {
       title: String,
       url: String,
       priority_rank: i64,
       labels: Vec<String>,
       updated_at: String,
   }
   nullable {
       priority: Option<String>,
   }
}}

record! { MergeQueueEntry {
   required {
       position: i64,
       state: String,
       pr_number: i64,
   }
   optional {
       title: String,
       url: String,
       branch: String,
       head: String,
   }
   nullable {
       ribbon_color: Option<String>,
   }
}}

record! { RepoRelease {
   required {
       tag: String,
   }
   optional {
       name: String,
       url: String,
       published_at: String,
   }
   nullable {

   }
}}

record! { RecentFailure {
   required {
       id: String,
       title: String,
       kind: RecentFailureKind,
       at_ms: i64,
       age_hours: f64,
   }
   optional {
       // The Zeroshot run that failed, when the failure came from one.
       run_id: String,
   }
   nullable {

   }
}}

string_enum! { RepoPipelineDataMainCi {
    Running => "running",
    Passing => "passing",
    Failing => "failing",
    Unknown => "unknown",
}}

string_enum! { RichPullRequestCi {
    Running => "running",
    Passing => "passing",
    Failing => "failing",
    Unknown => "unknown",
}}

string_enum! { PullRequestCi {
    Running => "running",
    Passing => "passing",
    Failing => "failing",
    Unknown => "unknown",
}}

string_enum! { RecentFailureKind {
    Run => "run",
    Rollback => "rollback",
    Ci => "ci",
}}
