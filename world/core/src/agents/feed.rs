//! Provider-owned agents use a self-contained contract; local transcripts are one adapter.
use std::{path::PathBuf, sync::Arc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use crate::{
    error::{Result, WorldError},
    feeds::FactoryFeedSource,
    host::{Host, default_host},
    world::schema::{self, ExternalAgent, HarnessIdentity},
};

pub const AGENT_FEED_VERSION: u32 = 1;
pub const AGENT_FEED_ENV: &str = "ZEROSHOT_WORLD_AGENT_FEED";

fn version_one(schema: &mut schemars::Schema) {
    schema.insert("const".into(), Value::from(AGENT_FEED_VERSION));
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentFeedPayload {
    #[schemars(transform = version_one)]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    #[schemars(extend("format" = "date-time"))]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<HarnessIdentity>,
    #[serde(default)]
    pub agents: Vec<ExternalAgent>,
    #[serde(default)]
    pub timeline: Vec<ExternalAgent>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for AgentFeedPayload {
    fn default() -> Self {
        Self {
            version: AGENT_FEED_VERSION,
            at: None,
            harnesses: vec![],
            agents: vec![],
            timeline: vec![],
            extra: Map::new(),
        }
    }
}

pub trait AgentFeed: Send + Sync {
    fn snapshot(&self) -> Result<AgentFeedPayload>;
    fn label(&self) -> String {
        "agent-feed".into()
    }
    fn cache_key(&self) -> String {
        format!("custom:{}", self.label())
    }
}

/// File/command selection follows the same rules as FactoryFeedSource.
#[derive(Debug, Clone)]
pub struct AgentFeedSource(FactoryFeedSource);

impl AgentFeedSource {
    pub fn parse(raw: &str) -> Result<Self> {
        if raw.trim().is_empty() {
            return Err(WorldError::InvalidInput(
                "agent feed source cannot be empty".into(),
            ));
        }
        FactoryFeedSource::parse(raw).map(Self)
    }
    pub fn snapshot_with(&self, host: &dyn Host) -> Result<AgentFeedPayload> {
        let raw = match &self.0 {
            FactoryFeedSource::File(path) => std::fs::read_to_string(path)?,
            FactoryFeedSource::Command(binary) => {
                let done = host.run(&[binary.to_string_lossy().into_owned()], None, 90, None);
                if !done.ok() {
                    return Err(WorldError::External(format!(
                        "agent feed '{}' failed (rc={}): {}",
                        binary.display(),
                        done.code,
                        done.text().chars().take(300).collect::<String>()
                    )));
                }
                done.out
            }
        };
        let payload: AgentFeedPayload =
            serde_path_to_error::deserialize(&mut serde_json::Deserializer::from_str(&raw))
                .map_err(|e| WorldError::External(format!("invalid agent-feed-v1 JSON: {e}")))?;
        validate(&payload)?;
        Ok(payload)
    }
}

pub(crate) fn validate(payload: &AgentFeedPayload) -> Result<()> {
    if payload.version != AGENT_FEED_VERSION {
        return Err(WorldError::External(format!(
            "unsupported agent-feed schema version {} (expected {AGENT_FEED_VERSION})",
            payload.version
        )));
    }
    if payload.at.as_ref().is_some_and(|at| {
        time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339).is_err()
    }) {
        return Err(WorldError::External(
            "agent-feed-v1 at must be an RFC3339 timestamp".into(),
        ));
    }
    if payload
        .agents
        .iter()
        .chain(&payload.timeline)
        .any(|a| a.id.trim().is_empty())
    {
        return Err(WorldError::External(
            "agent-feed-v1 agents require an id".into(),
        ));
    }
    Ok(())
}

impl AgentFeed for AgentFeedSource {
    fn snapshot(&self) -> Result<AgentFeedPayload> {
        self.snapshot_with(default_host())
    }
    fn label(&self) -> String {
        self.0.label()
    }
    fn cache_key(&self) -> String {
        self.0.cache_key()
    }
}

#[derive(Clone, Default)]
pub struct AgentFeedSet(Vec<Arc<dyn AgentFeed>>);
impl AgentFeedSet {
    pub fn none() -> Self {
        Self::default()
    }
    pub fn from_sources(sources: Vec<AgentFeedSource>) -> Self {
        Self(
            sources
                .into_iter()
                .map(|s| Arc::new(s) as Arc<dyn AgentFeed>)
                .collect(),
        )
    }
    pub fn with_feed(mut self, feed: Arc<dyn AgentFeed>) -> Self {
        self.0.push(feed);
        self
    }
    pub fn feeds(&self) -> &[Arc<dyn AgentFeed>] {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn cache_keys(&self) -> Vec<String> {
        self.0.iter().map(|f| f.cache_key()).collect()
    }
}

/// Adapts the existing transcript parser and its private parse cache to AgentFeed.
/// Its disk-derived routing is deliberately separate from authoritative external feeds.
pub struct LocalTranscriptAgentFeed {
    pub config_dir: PathBuf,
    pub entries: Vec<schema::Factory>,
    pub configs: Vec<crate::feeds::FactoryBinding>,
    pub unlisted: bool,
}
impl LocalTranscriptAgentFeed {
    pub(crate) fn load(&self) -> super::AgentHistory {
        // The transcript parser's legacy public APIs use JSON records. Keep this
        // conversion at the adapter boundary, outside typed snapshot assembly.
        let entries: Vec<Value> = self.entries.iter().map(schema::value).collect();
        super::AgentHistory::load(&entries, &self.configs, self.unlisted, &self.config_dir)
    }

    pub(crate) fn promote(
        &self,
        history: &super::AgentHistory,
        entries: &mut Vec<schema::Factory>,
    ) {
        if self.unlisted {
            let mut records = entries.iter().map(schema::value).collect();
            history.promote(&mut records, &self.configs, &mut |records, root| {
                let name = crate::world::entries::ensure_repo_entry(entries, root);
                *records = entries.iter().map(schema::value).collect();
                name
            });
        }
    }

    pub(crate) fn finish(
        &self,
        history: super::AgentHistory,
        entries: &[schema::Factory],
    ) -> AgentFeedPayload {
        let entries: Vec<Value> = entries.iter().map(schema::value).collect();
        AgentFeedPayload {
            timeline: history
                .finish(&entries, &self.configs)
                .iter()
                .filter_map(schema::field)
                .collect(),
            ..Default::default()
        }
    }
}

impl AgentFeed for LocalTranscriptAgentFeed {
    fn snapshot(&self) -> Result<AgentFeedPayload> {
        let history = self.load();
        let mut entries = self.entries.clone();
        self.promote(&history, &mut entries);
        Ok(self.finish(history, &entries))
    }
    fn label(&self) -> String {
        "local-transcripts".into()
    }
}
