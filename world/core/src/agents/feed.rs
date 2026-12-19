//! Explicit, local Agent Feed v1 sources. Payloads describe activity, never discovery or commands.
use crate::{
    error::{Result, WorldError},
    feeds::{FactoryBinding, FactoryFeedSource},
    host::{Host, default_host},
    world::schema::{self, EntityId, ExternalAgent, HarnessDescriptor},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{fmt, path::PathBuf, sync::Arc};

pub const AGENT_FEED_VERSION: u32 = 1;
pub const AGENT_FEED_ENV: &str = "ZEROSHOT_WORLD_AGENT_FEED";

fn version_one(schema: &mut schemars::Schema) {
    schema.insert("const".into(), Value::from(AGENT_FEED_VERSION));
    schema.remove("minimum");
}

fn required_session(schema: &mut schemars::Schema) {
    if let Some(span) = schema
        .pointer_mut("/properties/spans/items")
        .and_then(Value::as_object_mut)
    {
        span.insert("minItems".into(), Value::from(2));
        span.insert("maxItems".into(), Value::from(2));
    }
    if let Some(object) = schema.as_object_mut() {
        object.insert("required".into(), serde_json::json!(["id", "title"]));
        if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
            for name in ["id", "title"] {
                if let Some(field) = properties.get_mut(name).and_then(Value::as_object_mut) {
                    field.insert("minLength".into(), Value::from(1));
                }
            }
        }
    }
}

/// A provider's sessions. Invalid individual records are diagnosed without hiding valid peers.
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentFeedPayload {
    #[schemars(transform = version_one)]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(with = "Vec<HarnessDescriptor>")]
    pub harnesses: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(with = "Vec<AgentFeedSession>")]
    pub agents: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(with = "Vec<AgentFeedSession>")]
    pub timeline: Vec<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Explicit links take precedence over compatibility aliases and never authorize filesystem access.
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(transform = required_session)]
pub struct AgentFeedSession {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub repository: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub run: Option<EntityId>,
    #[serde(flatten)]
    pub agent: ExternalAgent,
}

pub trait AgentFeed: Send + Sync {
    fn snapshot(&self) -> Result<AgentFeedPayload>;
    fn label(&self) -> String {
        "agent-feed".into()
    }
    /// Stable namespace for session and harness IDs. Distinct providers must use distinct keys.
    fn cache_key(&self) -> String {
        format!("custom:{}", self.label())
    }
}

/// Uses the same file/command convention as Factory Feed: JSON suffix or one executable, no shell.
#[derive(Debug, Clone, PartialEq, Eq)]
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
        let raw = self.0.read_with(host, "agent")?;
        let payload = serde_json::from_str(&raw)
            .map_err(|err| WorldError::External(format!("invalid agent-feed-v1 JSON: {err}")))?;
        validate_version(&payload)?;
        Ok(payload)
    }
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

pub(super) fn validate_version(payload: &AgentFeedPayload) -> Result<()> {
    if payload.version != AGENT_FEED_VERSION {
        return Err(WorldError::External(format!(
            "unsupported agent-feed schema version {} (expected {AGENT_FEED_VERSION})",
            payload.version
        )));
    }
    Ok(())
}

#[derive(Clone, Default)]
pub struct AgentFeedSet(Vec<Arc<dyn AgentFeed>>);
impl fmt::Debug for AgentFeedSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("AgentFeedSet")
            .field(&self.cache_keys())
            .finish()
    }
}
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
    pub fn from_feeds(feeds: Vec<Arc<dyn AgentFeed>>) -> Self {
        Self(feeds)
    }
    pub fn with_feed(mut self, feed: Arc<dyn AgentFeed>) -> Self {
        self.0.push(feed);
        self
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn feeds(&self) -> &[Arc<dyn AgentFeed>] {
        &self.0
    }
    pub fn cache_keys(&self) -> Vec<String> {
        self.0.iter().map(|f| f.cache_key()).collect()
    }
}

/// Constructed only by the collector after the host opts into local transcript discovery.
pub(crate) struct LocalAgentFeed {
    pub entries: Vec<Value>,
    pub configs: Vec<FactoryBinding>,
    pub unlisted: bool,
    pub config_dir: PathBuf,
}
impl AgentFeed for LocalAgentFeed {
    fn snapshot(&self) -> Result<AgentFeedPayload> {
        Ok(AgentFeedPayload {
            version: AGENT_FEED_VERSION,
            timeline: super::AgentHistory::load(
                &self.entries,
                &self.configs,
                self.unlisted,
                &self.config_dir,
            )
            .into_raw(),
            ..Default::default()
        })
    }
    fn label(&self) -> String {
        "local-transcripts".into()
    }
}

#[cfg(test)]
#[path = "feed_tests.rs"]
mod tests;
