//! Descriptor-driven local coding-agent discovery and 30-day session history timelines.
use serde_json::Value;

mod feed;
mod files;
pub use feed::{
    AGENT_FEED_ENV, AGENT_FEED_VERSION, AgentFeed, AgentFeedSet, AgentFeedSource, AgentFeedPayload,
    LocalTranscriptAgentFeed,
};
pub(crate) use feed::validate as validate_feed;
pub mod harnesses;
mod history;
mod observations;
mod parsing;
mod recent_sessions;
mod routing;
mod sessions;
mod thread_store;
mod transcript;
mod values;

pub type EnsureRepoFn<'a> = &'a mut dyn FnMut(&mut Vec<Value>, &str) -> String;
pub type MatchFolderFn<'a> = &'a dyn Fn(Option<&str>, Option<&str>, &[String]) -> Option<String>;

pub(crate) use history::{AgentHistory, TIMELINE_SESSIONS};
pub use history::{HistoryOptions, external_agent_timeline, history_with};
pub use observations::record_live_observations;
pub use parsing::project_dir;
pub(crate) use routing::is_internal_data_path;
pub use routing::{Attachment, attach_agents, attach_with};
