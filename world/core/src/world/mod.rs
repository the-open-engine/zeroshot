//! World snapshot assembly and configuration shared by the browser and desktop launchers.
pub mod collisions;
mod discovery;
mod entries;
mod expedition_route;
pub mod health;
mod last_map;
mod metadata;
pub mod schema;
mod snapshot;
mod sources;
mod store;
mod targets;

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use regex::Regex;
use serde_json::{Value, json};

use crate::host;

pub use schema::{
    ExpeditionEntry, ExternalAgentEntry, FactoryEntry, HostConfig, HostLink, LaneEntry, Marker,
    Relation, SettlementSummary, SkinEntry, WorkerEntry, WorldSnapshot,
};
pub use snapshot::{snapshot_once, snapshot_once_with_feeds, snapshot_public_once};
pub use store::WorldStore;
pub(crate) use store::{VillageSource, village_source_in};

/// Additive snapshot and service readiness contract.
pub const SCHEMA_VERSION: u32 = 1;

pub fn snapshot_typed(
    paths: &[String],
    include_unlisted_runs: bool,
    focus: Option<usize>,
    all_runs: Option<Vec<Value>>,
) -> serde_json::Result<(WorldSnapshot, Vec<u8>)> {
    let feeds = crate::feeds::FactoryFeedSet::from_env().unwrap_or_default();
    snapshot_typed_with_feeds(paths, include_unlisted_runs, focus, all_runs, feeds)
}

pub fn snapshot_typed_with_feeds(
    paths: &[String],
    include_unlisted_runs: bool,
    focus: Option<usize>,
    all_runs: Option<Vec<Value>>,
    factory_feeds: crate::feeds::FactoryFeedSet,
) -> serde_json::Result<(WorldSnapshot, Vec<u8>)> {
    let raw =
        snapshot_once_with_feeds(paths, include_unlisted_runs, focus, all_runs, factory_feeds);
    WorldSnapshot::publish(raw)
}

pub fn snapshot_public_typed(
    paths: &[String],
    include_unlisted_runs: bool,
    focus: Option<usize>,
) -> serde_json::Result<(WorldSnapshot, Vec<u8>)> {
    let raw = snapshot_public_once(paths, include_unlisted_runs, focus);
    WorldSnapshot::publish_public(raw)
}

fn config_dir() -> PathBuf {
    host::home_dir().join(".config")
}

fn read_registry(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

pub fn registry(override_path: Option<&PathBuf>) -> Vec<String> {
    if let Some(path) = override_path {
        return read_registry(path);
    }
    crate::target_store::read_targets_in(&crate::target_store::default_config_dir())
}

pub fn discover_paths() -> Vec<String> {
    let mut paths = std::env::current_dir()
        .map(|cwd| discovery::local_targets(&cwd))
        .unwrap_or_default();
    for path in registry(None) {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

const BUNDLED_SKINS: [&str; 3] = ["world", "orbital", "blueprint"];
#[allow(clippy::expect_used)] // Literal pattern: compiling it cannot fail at runtime.
static SKIN_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[a-z0-9][a-z0-9_-]*\.js\z").expect("literal regex"));

fn skin_dirs(directory: Option<&Path>) -> Vec<PathBuf> {
    if let Some(path) = directory {
        return vec![path.to_owned()];
    }
    vec![config_dir().join("zeroshot-world/skins")]
}

fn skin_path(base: &Path, filename: &str) -> Option<PathBuf> {
    if !SKIN_NAME.is_match(filename) {
        return None;
    }
    let candidate = base.join(filename).canonicalize().ok()?;
    (candidate.parent() == Some(base) && candidate.is_file()).then_some(candidate)
}

pub fn user_skin_asset(filename: &str, directory: Option<&Path>) -> Option<Vec<u8>> {
    skin_dirs(directory)
        .iter()
        .filter_map(|dir| dir.canonicalize().ok())
        .filter_map(|base| skin_path(&base, filename))
        .find_map(|file| fs::read(file).ok())
}

fn catalog_directory(dir: PathBuf, seen: &mut BTreeSet<String>, catalog: &mut Vec<SkinEntry>) {
    let Ok(base) = dir.canonicalize() else { return };
    let Ok(listing) = base.read_dir() else { return };
    let files: BTreeSet<_> = listing
        .flatten()
        .filter_map(|file| file.file_name().into_string().ok())
        .collect();
    for file in files {
        let Some(id) = file.strip_suffix(".js") else {
            continue;
        };
        if skin_path(&base, &file).is_some() && seen.insert(id.to_owned()) {
            catalog.push(SkinEntry {
                id: id.to_owned(),
                url: format!("/user-skins/{file}"),
                builtin: false,
            });
        }
    }
}

pub fn skin_entries(directory: Option<&Path>) -> Vec<SkinEntry> {
    let mut seen = BTreeSet::from(BUNDLED_SKINS.map(str::to_owned));
    let mut catalog = BUNDLED_SKINS
        .iter()
        .map(|id| SkinEntry {
            id: (*id).to_owned(),
            url: format!("/ui/skins/{id}.js"),
            builtin: true,
        })
        .collect();
    for dir in skin_dirs(directory) {
        catalog_directory(dir, &mut seen, &mut catalog);
    }
    catalog
}

pub fn skin_catalog(directory: Option<&Path>) -> Vec<Value> {
    skin_entries(directory)
        .into_iter()
        .map(|entry| json!(entry))
        .collect()
}
