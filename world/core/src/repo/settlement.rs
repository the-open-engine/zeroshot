//! Settlements are measured at the remote default commit, falling back to the local HEAD.
mod checkpoints;
mod children;
mod diff;
mod history;
mod progressive;
mod release;
pub use progressive::local_settlement;
mod timeline;
mod versions;
pub use versions::{replay_versions, ReplayVersion};
use serde_json::{Value, json};
use std::sync::LazyLock;
pub use timeline::commit_days;

use super::{
    cache::{Cache, DiskCache},
    git_tools::git_text,
};
pub use checkpoints::{checkpoint_summary, checkpoint_summary_payload, run_checkpoints};
pub use diff::lane_diff;

static SETTLEMENTS: LazyLock<Cache<String, Value>> = LazyLock::new(Cache::new);
static SETTLEMENTS_DISK: DiskCache = DiskCache::new("settlements.json");
/// Older frames have single-level subfolder inventories capped at six buildings.
const SETTLEMENTS_DISK_VERSION: u64 = 10;

pub fn git_head(root: &str, reference: &str) -> Option<String> {
    let out = git_text(root, &["rev-parse", "--verify", "--quiet", reference], 5)?;
    (!out.trim().is_empty()).then(|| out.trim().to_owned())
}

fn symbolic_origin(root: &str) -> Option<String> {
    let out = git_text(
        root,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
        5,
    )?;
    (!out.trim().is_empty()).then(|| out.trim().to_owned())
}

fn origin_default(root: &str) -> Option<(String, String)> {
    symbolic_origin(root)
        .into_iter()
        .chain(["origin/main", "origin/master", "origin/dev"].map(str::to_owned))
        .find_map(|name| git_head(root, &name).map(|head| (name, head)))
}

pub fn canonical_ref(root: &str) -> Option<(String, String)> {
    if root.is_empty() {
        return None;
    }
    origin_default(root).or_else(|| Some(("HEAD".into(), git_head(root, "HEAD")?)))
}

pub fn current_branch(root: &str) -> Option<String> {
    let out = git_text(root, &["rev-parse", "--abbrev-ref", "HEAD"], 5)?;
    (!out.trim().is_empty()).then(|| out.trim().to_owned())
}

pub fn default_branch(root: &str) -> String {
    if let Some(name) = symbolic_origin(root) {
        return name.strip_prefix("origin/").unwrap_or(&name).to_owned();
    }
    ["main", "master"]
        .into_iter()
        .find(|name| git_head(root, name).is_some())
        .unwrap_or("HEAD")
        .to_owned()
}

pub fn repo_settlement(root: &str) -> Option<Value> {
    repo_settlement_progressive(root, &mut |_| {})
}

fn matches_revision(data: &Value, reference: &str, head: &str, tags: &str) -> bool {
    data["head"] == head && data["ref"] == reference && data["releaseTags"] == tags
}

pub fn repo_settlement_progressive(root: &str, publish: &mut dyn FnMut(Value)) -> Option<Value> {
    let Some((reference, head)) = canonical_ref(root) else {
        return Some(local_settlement(root));
    };
    let key = root.to_owned();
    // Tags can change without HEAD moving. This runs only in background hydration (or --json).
    let tags = release::tags(root).unwrap_or_default();
    if let Some(cached) = SETTLEMENTS.get(&key)
        && matches_revision(&cached, &reference, &head, &tags)
    {
        return Some(cached);
    }
    if let Some(saved) = SETTLEMENTS_DISK.get(&key)
        && saved["v"] == SETTLEMENTS_DISK_VERSION
        && matches_revision(&saved["data"], &reference, &head, &tags)
    {
        let data = saved["data"].clone();
        SETTLEMENTS.put(key, data.clone());
        return Some(data);
    }
    let mut data = progressive::hydrate(root, &reference, &head, publish)?;
    data["releaseReplay"] = release::discover(root, &tags).unwrap_or(Value::Null);
    data["releaseTags"] = json!(tags);
    SETTLEMENTS.put(key.clone(), data.clone());
    SETTLEMENTS_DISK.put(key, json!({"v": SETTLEMENTS_DISK_VERSION, "data": data}));
    Some(data)
}
