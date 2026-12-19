//! Provider-agnostic Factory Feed v1 interface.
//!
//! Zeroshot World visualizes factories from any backend (hosted Platform factories,
//! local autonomous loops, CI pipelines, or custom adapters) through one typed,
//! self-contained JSON contract (`factory-feed-v1`). World never hardcodes private
//! binaries and never reads another tool's internal files from disk.
use super::items;
use crate::{
    error::{Result, WorldError},
    host::{Host, default_host, expand_tilde, which},
    world::schema,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::BTreeSet,
    env, fmt, fs,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const FACTORY_FEED_VERSION: u32 = 1;
pub const FACTORY_FEED_ENV: &str = "ZEROSHOT_WORLD_FACTORY_FEED";

fn version_one(schema: &mut schemars::Schema) {
    if let Some(object) = schema.as_object_mut() {
        object.insert("const".into(), Value::from(FACTORY_FEED_VERSION));
        object.remove("minimum");
    }
}

/// Provider-agnostic interface for loading factory state into World.
///
/// Implementations may read a JSON file, run an executable adapter, query an API,
/// or return in-memory data in tests.
pub trait FactoryFeed: Send + Sync {
    fn snapshot(&self) -> Result<FactoryFeedPayload>;

    /// Human-readable name used in error isolation entries.
    fn label(&self) -> String {
        "factory-feed".into()
    }

    /// Stable source identifier for run identity and startup preview cache keys.
    /// Override when the display label can change or is shared by several feeds.
    fn cache_key(&self) -> String {
        format!("custom:{}", self.label())
    }
}

/// Self-contained `factory-feed-v1` envelope produced by any factory backend.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FactoryFeedPayload {
    #[schemars(transform = version_one)]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<Value>,
    #[serde(default)]
    pub factories: Vec<FactoryFeedEntry>,
    /// Explicit authorized views. When present, these replace the v1 compatibility rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub workspaces: Option<Vec<schema::WorkspaceState>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One factory in a `factory-feed-v1` payload.
///
/// Only `name` is required. Hosted factories (such as Zeroshot Platform factories)
/// need no local checkout or filesystem paths; local lane-based factories can
/// attach `repoRoot`, `lanes`, `graph`, `operations`, and timeline records.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FactoryFeedEntry {
    pub name: String,
    /// Provider-verified repository identity, when available. Otherwise World
    /// derives a credential-free alias from the selected checkout or web URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub repo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub title_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub repo_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub web_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub base_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub work_source: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lanes: Vec<schema::Lane>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub graph: Option<schema::FlowNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graph_profiles: Vec<schema::GraphProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roster: Vec<schema::CrewMember>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operations: Option<schema::Operations>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<schema::Change>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub kept_changes: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<schema::WorkItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub history_total: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub delivered_total: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<schema::Category>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ledger_timeline: Vec<schema::WorkItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub change_timeline: Vec<schema::Change>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run_timeline: Vec<schema::Run>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue_timeline: Vec<schema::WorkItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub epic_timeline: Vec<schema::WorkItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alert_timeline: Vec<schema::WorkItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub epics: Vec<schema::WorkItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owner_alerts: Vec<schema::WorkItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<Vec<schema::WorkItem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub paused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub last_run_failed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stalled: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub stall_config: Option<schema::FactoryStallConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub triggers: Option<schema::FactoryTriggers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = schema::non_null)]
    pub error: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Minimal routing metadata derived from a `FactoryFeedEntry` for correlating
/// local coding-agent sessions and zeroshot runs with a factory's checkouts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaneBinding {
    pub name: String,
    pub checkout: PathBuf,
    #[serde(default)]
    pub workspace: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactoryBinding {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    #[serde(default)]
    pub title_prefix: String,
    #[serde(default)]
    pub base_branch: String,
    #[serde(default)]
    pub lanes: Vec<LaneBinding>,
}

impl FactoryBinding {
    pub(crate) fn repository_root(&self, entry: &FactoryFeedEntry) -> Option<String> {
        self.lanes
            .first()
            .filter(|_| self.lanes.iter().any(|lane| !lane.workspace))
            .and_then(|lane| crate::repo::repo_root(&lane.checkout))
            .or_else(|| {
                entry
                    .repo_root
                    .as_deref()
                    .map(expand_tilde)
                    .and_then(|path| crate::repo::repo_root(&path))
            })
    }

    /// Preserve the entry/configuration association when display names collide.
    pub(crate) fn for_entry<'a>(configs: &'a [Self], entry: &Value) -> Option<&'a Self> {
        let mut matching = configs.iter().filter(|cfg| {
            entry["factory"] == cfg.name && cfg.repo_id.as_deref() == entry["repoId"].as_str()
        });
        if let Some(first) = matching.next() {
            return matching.next().is_none().then_some(first);
        }
        let mut named = configs.iter().filter(|cfg| entry["factory"] == cfg.name);
        let first = named.next()?;
        (first.repo_id.is_none() && named.next().is_none()).then_some(first)
    }
}

impl FactoryFeedEntry {
    pub fn binding(&self) -> FactoryBinding {
        let lanes = self
            .lanes
            .iter()
            .filter_map(|lane| {
                let checkout = lane.checkout.as_deref().filter(|s| !s.is_empty())?;
                Some(LaneBinding {
                    name: lane.lane.clone(),
                    checkout: expand_tilde(checkout),
                    workspace: lane
                        .extra
                        .get("workspace")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                })
            })
            .collect();
        let mut binding = FactoryBinding {
            name: self.name.clone(),
            repo_id: self.repo_id.clone(),
            title_prefix: self.title_prefix.clone().unwrap_or_default(),
            base_branch: self
                .base_branch
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "main".into()),
            lanes,
        };
        binding.repo_id = binding.repo_id.clone().or_else(|| {
            binding
                .repository_root(self)
                .as_deref()
                .and_then(crate::repo::git_tools::repository_id)
                .or_else(|| {
                    self.web_url
                        .as_deref()
                        .and_then(crate::repo::git_tools::remote_id)
                })
        });
        binding
    }
}

/// Built-in factory feed source configured via `--factory-feed` or
/// `ZEROSHOT_WORLD_FACTORY_FEED`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FactoryFeedSource {
    /// Static or pre-generated `factory-feed-v1` JSON document on disk.
    File(PathBuf),
    /// Executable command that writes a `factory-feed-v1` JSON object to stdout.
    Command(PathBuf),
}

impl FactoryFeedSource {
    /// Parse a feed specification into a JSON file or executable command.
    ///
    /// Paths ending in `.json` (case-insensitive) are treated as JSON feed files.
    /// All other values are resolved as executable paths or `PATH` commands.
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(WorldError::InvalidInput(
                "factory feed source cannot be empty".into(),
            ));
        }
        let expanded = expand_tilde(trimmed);
        if expanded
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            return Ok(Self::File(expanded));
        }
        let has_sep = trimmed.contains('/') || trimmed.contains('\\') || trimmed.starts_with('~');
        if !has_sep {
            let path_env = env::var_os("PATH").unwrap_or_default();
            if let Some(found) = which(trimmed, &path_env) {
                return Ok(Self::Command(found));
            }
        }
        Ok(Self::Command(expanded))
    }

    /// Stable identifier used in error reporting and startup preview cache keys.
    ///
    /// Relative paths are resolved against the current working directory so launches
    /// from different directories do not share saved startup maps.
    pub fn cache_key(&self) -> String {
        match self {
            Self::File(path) => format!("file:{}", resolve_cache_path(path).display()),
            Self::Command(path) => format!("cmd:{}", resolve_cache_path(path).display()),
        }
    }

    pub fn label(&self) -> String {
        let path = match self {
            Self::File(path) | Self::Command(path) => path,
        };
        path.file_stem()
            .or_else(|| path.file_name())
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("factory-feed")
            .to_owned()
    }

    /// Fetch and validate a `factory-feed-v1` payload using the supplied `Host`.
    pub fn snapshot_with(&self, host: &dyn Host) -> Result<FactoryFeedPayload> {
        parse_payload(&self.read_with(host, "factory")?)
    }

    pub(crate) fn read_with(&self, host: &dyn Host, kind: &str) -> Result<String> {
        match self {
            Self::File(path) => fs::read_to_string(path).map_err(|err| {
                WorldError::External(format!("cannot read {kind} feed {}: {err}", path.display()))
            }),
            Self::Command(binary) => {
                let command = vec![binary.to_string_lossy().into_owned()];
                let done = host.run(&command, None, 90, None);
                if !done.ok() {
                    return Err(WorldError::External(format!(
                        "{kind} feed '{}' failed (rc={}): {}",
                        binary.display(),
                        done.code,
                        done.text().chars().take(300).collect::<String>()
                    )));
                }
                Ok(done.out)
            }
        }
    }
}

fn resolve_cache_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    fs::canonicalize(&absolute).unwrap_or(absolute)
}

impl FactoryFeed for FactoryFeedSource {
    fn snapshot(&self) -> Result<FactoryFeedPayload> {
        self.snapshot_with(default_host())
    }

    fn label(&self) -> String {
        FactoryFeedSource::label(self)
    }

    fn cache_key(&self) -> String {
        FactoryFeedSource::cache_key(self)
    }
}

fn parse_payload(raw: &str) -> Result<FactoryFeedPayload> {
    let payload: FactoryFeedPayload =
        serde_path_to_error::deserialize(&mut serde_json::Deserializer::from_str(raw))
            .map_err(|err| WorldError::External(format!("invalid factory-feed-v1 JSON: {err}")))?;
    if payload.version != FACTORY_FEED_VERSION {
        return Err(WorldError::External(format!(
            "unsupported factory-feed schema version {} (expected {FACTORY_FEED_VERSION})",
            payload.version
        )));
    }
    for view in payload.workspaces.iter().flatten() {
        if view.scope.id.trim().is_empty()
            || view.scope.sources.is_empty()
            || view
                .scope
                .sources
                .iter()
                .any(|source| source.trim().is_empty())
        {
            return Err(WorldError::External(
                "invalid workspace scope: an ID and authorized sources are required".into(),
            ));
        }
    }
    for entry in &payload.factories {
        if entry.name.trim().is_empty() && entry.error.is_none() {
            return Err(WorldError::External(
                "invalid factory-feed-v1 entry: missing name".into(),
            ));
        }
    }
    Ok(payload)
}

/// Already-resolved set of factory feeds.
///
/// Resolved once at the CLI or library entry point so downstream snapshot
/// assembly, startup preview caching, and `--public` exports never re-read
/// environment variables or disagree on active feeds. Callers may combine
/// built-in CLI/env sources with custom [`FactoryFeed`] implementations.
#[derive(Clone, Default)]
pub struct FactoryFeedSet(Vec<Arc<dyn FactoryFeed>>);

impl fmt::Debug for FactoryFeedSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FactoryFeedSet")
            .field(&self.cache_keys())
            .finish()
    }
}

impl FactoryFeedSet {
    pub fn none() -> Self {
        Self(Vec::new())
    }

    pub fn from_sources(sources: Vec<FactoryFeedSource>) -> Self {
        Self(
            sources
                .into_iter()
                .map(|source| Arc::new(source) as Arc<dyn FactoryFeed>)
                .collect(),
        )
    }

    pub fn from_feeds(feeds: Vec<Arc<dyn FactoryFeed>>) -> Self {
        Self(feeds)
    }

    pub fn push(&mut self, feed: Arc<dyn FactoryFeed>) {
        self.0.push(feed);
    }

    pub fn with_feed(mut self, feed: Arc<dyn FactoryFeed>) -> Self {
        self.push(feed);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn feeds(&self) -> &[Arc<dyn FactoryFeed>] {
        &self.0
    }

    pub fn cache_keys(&self) -> Vec<String> {
        self.0.iter().map(|feed| feed.cache_key()).collect()
    }
}

pub(super) fn runs(feed: &Value) -> impl Iterator<Item = &Value> {
    items(&feed["workflows"])
        .iter()
        .flat_map(|w| items(&w["jobs"]))
        .flat_map(|j| items(&j["runs"]))
}

pub fn claimed_operation_ids(reports: &[Value]) -> BTreeSet<String> {
    reports
        .iter()
        .flat_map(|r| runs(&r["operations"]))
        .filter_map(|r| r["id"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::host::CmdResult;
    use serde_json::json;
    use std::sync::Mutex;
    use time::OffsetDateTime;

    struct MockHost {
        result: CmdResult,
        seen: Mutex<Vec<Vec<String>>>,
    }

    impl MockHost {
        fn ok(out: impl Into<String>) -> Self {
            Self {
                result: CmdResult {
                    code: 0,
                    out: out.into(),
                    err: String::new(),
                },
                seen: Mutex::new(Vec::new()),
            }
        }

        fn fail(code: i32, err: impl Into<String>) -> Self {
            Self {
                result: CmdResult {
                    code,
                    out: String::new(),
                    err: err.into(),
                },
                seen: Mutex::new(Vec::new()),
            }
        }
    }

    impl Host for MockHost {
        fn now(&self) -> OffsetDateTime {
            OffsetDateTime::UNIX_EPOCH
        }

        fn run(
            &self,
            command: &[String],
            _cwd: Option<&Path>,
            _timeout_secs: u64,
            _stdin: Option<&str>,
        ) -> CmdResult {
            self.seen.lock().unwrap().push(command.to_vec());
            self.result.clone()
        }
    }

    #[test]
    fn parses_hosted_platform_factory_without_local_paths() {
        let payload = parse_payload(
            &json!({
                "version": 1,
                "factories": [{
                    "name": "platform-payments",
                    "workSource": "schedule",
                    "webUrl": "https://github.com/acme/payments",
                    "graphProfiles": [{
                        "name": "PR Review Factory",
                        "graphId": "sha256:abc",
                        "factoryId": "fac_01",
                        "canStart": true,
                        "nodes": [
                            {"name": "worker", "kind": "agent", "stage": 0},
                            {"name": "review", "kind": "agent", "stage": 1}
                        ],
                        "edges": [
                            {"from": "worker", "to": "review"}
                        ]
                    }]
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(payload.factories.len(), 1);
        let entry = &payload.factories[0];
        assert_eq!(entry.name, "platform-payments");
        assert_eq!(
            entry.web_url.as_deref(),
            Some("https://github.com/acme/payments")
        );
        assert_eq!(entry.graph_profiles.len(), 1);
        assert_eq!(
            entry.graph_profiles[0].factory_id.as_deref(),
            Some("fac_01")
        );
        let binding = entry.binding();
        assert_eq!(binding.base_branch, "main");
        assert!(binding.lanes.is_empty());
    }

    #[test]
    fn factory_feed_source_parses_json_files_and_commands() {
        assert_eq!(
            FactoryFeedSource::parse("/tmp/platform-factories.json").unwrap(),
            FactoryFeedSource::File(PathBuf::from("/tmp/platform-factories.json"))
        );
        assert_eq!(
            FactoryFeedSource::parse("/usr/local/bin/my-adapter").unwrap(),
            FactoryFeedSource::Command(PathBuf::from("/usr/local/bin/my-adapter"))
        );
        assert!(FactoryFeedSource::parse("   ").is_err());
    }

    #[test]
    fn file_feed_loads_entries_and_rejects_wrong_version() {
        let dir = tempfile::tempdir().unwrap();
        let feed_path = dir.path().join("factories.json");
        fs::write(
            &feed_path,
            json!({
                "version": 1,
                "factories": [{"name": "hosted-api"}]
            })
            .to_string(),
        )
        .unwrap();
        let source = FactoryFeedSource::File(feed_path.clone());
        let data = source.snapshot().unwrap();
        assert_eq!(data.factories.len(), 1);
        assert_eq!(data.factories[0].name, "hosted-api");

        fs::write(&feed_path, r#"{"version": 2, "factories": []}"#).unwrap();
        let err = source.snapshot().unwrap_err().to_string();
        assert!(
            err.contains("unsupported factory-feed schema version"),
            "{err}"
        );
    }

    #[test]
    fn command_feed_invokes_executable_directly_without_magic_subcommands() {
        let host = MockHost::ok(
            json!({
                "version": 1,
                "factories": [{"name": "custom-ci"}]
            })
            .to_string(),
        );
        let source = FactoryFeedSource::Command(PathBuf::from("/bin/my-feed"));
        let out = source.snapshot_with(&host).unwrap();
        assert_eq!(out.factories[0].name, "custom-ci");
        assert_eq!(host.seen.lock().unwrap()[0], vec!["/bin/my-feed"]);

        let failing = MockHost::fail(2, "boom");
        let err = source.snapshot_with(&failing).unwrap_err().to_string();
        assert!(err.contains("factory feed '/bin/my-feed' failed"), "{err}");
    }

    #[test]
    fn factory_feed_set_builds_stable_cache_keys_and_rejects_empty_entries() {
        let (file_path, cmd_path) = if cfg!(windows) {
            (
                PathBuf::from(r"C:\tmp\platform.json"),
                PathBuf::from(r"C:\usr\local\bin\adapter"),
            )
        } else {
            (
                PathBuf::from("/tmp/platform.json"),
                PathBuf::from("/usr/local/bin/adapter"),
            )
        };
        let set = FactoryFeedSet::from_sources(vec![
            FactoryFeedSource::File(file_path.clone()),
            FactoryFeedSource::Command(cmd_path.clone()),
        ]);
        assert!(!set.is_empty());
        assert_eq!(
            set.cache_keys(),
            vec![
                format!("file:{}", file_path.display()),
                format!("cmd:{}", cmd_path.display()),
            ]
        );
        assert!(FactoryFeedSet::none().is_empty());
        assert!(FactoryFeedSource::parse("   ").is_err());
    }

    #[test]
    fn relative_feed_paths_resolve_against_cwd_in_cache_keys() {
        let rel = FactoryFeedSource::File(PathBuf::from("./feed.json"));
        let key = rel.cache_key();
        let cwd = env::current_dir().unwrap();
        let expected_prefix = format!("file:{}", cwd.display());
        assert!(
            key.starts_with(&expected_prefix),
            "expected absolute cache key starting with {expected_prefix}, got {key}"
        );
    }

    #[test]
    fn custom_factory_feed_trait_plugs_into_feed_set() {
        struct InMemoryFeed;
        impl FactoryFeed for InMemoryFeed {
            fn snapshot(&self) -> Result<FactoryFeedPayload> {
                Ok(FactoryFeedPayload {
                    version: FACTORY_FEED_VERSION,
                    factories: vec![FactoryFeedEntry {
                        name: "in-memory-platform".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                })
            }
            fn label(&self) -> String {
                "platform-target".into()
            }
            fn cache_key(&self) -> String {
                "target:platform".into()
            }
        }
        let set = FactoryFeedSet::none().with_feed(Arc::new(InMemoryFeed));
        assert_eq!(set.cache_keys(), vec!["target:platform"]);
        assert_eq!(set.feeds().len(), 1);
        assert_eq!(set.feeds()[0].label(), "platform-target");
        let payload = set.feeds()[0].snapshot().unwrap();
        assert_eq!(payload.factories[0].name, "in-memory-platform");
    }
}
