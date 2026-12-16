//! Explicit inputs shared by live stores and one-shot snapshots.
use std::{path::PathBuf, sync::Arc};

use crate::{
    agents::AgentFeedSet,
    feeds::{FactoryFeedSet, RunFeed, CliRunFeed},
};

/// World never resolves feeds or configuration directories from the process environment.
/// Launchers supply the directory and opt into discovery and external agent sessions.
#[derive(Clone)]
pub struct WorldConfig {
    pub paths: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    pub unlisted: bool,
    pub include_agents: bool,
    pub focus: Option<usize>,
    /// Target settings, markers, and the `harnesses` override directory.
    pub config_dir: PathBuf,
    pub factory_feeds: FactoryFeedSet,
    pub agent_feeds: AgentFeedSet,
    pub run_feed: Arc<dyn RunFeed>,
}

impl WorldConfig {
    /// Start with no targets, feeds, broad discovery, or external agent scans.
    pub fn new(config_dir: impl Into<PathBuf>) -> Self {
        Self {
            paths: Arc::new(Vec::new),
            unlisted: false,
            include_agents: false,
            focus: None,
            config_dir: config_dir.into(),
            factory_feeds: FactoryFeedSet::none(),
            agent_feeds: AgentFeedSet::none(),
            run_feed: Arc::new(CliRunFeed::default()),
        }
    }

    pub fn paths(mut self, paths: Arc<dyn Fn() -> Vec<String> + Send + Sync>) -> Self {
        self.paths = paths;
        self
    }

    pub fn unlisted(mut self, unlisted: bool) -> Self {
        self.unlisted = unlisted;
        self
    }

    pub fn include_agents(mut self, include_agents: bool) -> Self {
        self.include_agents = include_agents;
        self
    }

    pub fn focus(mut self, focus: Option<usize>) -> Self {
        self.focus = focus;
        self
    }

    pub fn factory_feeds(mut self, factory_feeds: FactoryFeedSet) -> Self {
        self.factory_feeds = factory_feeds;
        self
    }
    pub fn agent_feeds(mut self, feeds: AgentFeedSet) -> Self {
        self.agent_feeds = feeds;
        self
    }
    pub fn run_feed(mut self, feed: Arc<dyn RunFeed>) -> Self {
        self.run_feed = feed;
        self
    }
}
