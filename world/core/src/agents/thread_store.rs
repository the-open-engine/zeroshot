mod sqlite;
use crate::agents::harnesses::Descriptor;
use serde_json::Value;
pub(super) use sqlite::select;
use std::path::Path;

/// Threads people ran, with the name Codex generated for each. Threads Codex ran for automation
/// (`codex exec`) stay out, as they do from the live list. Older stores without those columns fall
/// back to every thread and its title.
pub(super) fn history_threads(home: &Path, d: &Descriptor, cutoff: f64) -> Vec<Value> {
    let since = cutoff as i64;
    let named = format!(
        "SELECT id,name,title,cwd,created_at,updated_at,model,rollout_path FROM threads WHERE updated_at >= {since}
         AND (originator IS NULL OR originator != 'codex_exec') AND (source IS NULL OR source != 'exec')
         ORDER BY updated_at DESC LIMIT 200"
    );
    let plain = format!(
        "SELECT id,title,cwd,created_at,updated_at,model,rollout_path FROM threads WHERE updated_at >= {since} ORDER BY updated_at DESC LIMIT 200"
    );
    sqlite::threads_or(home, d, &named, &plain)
}
