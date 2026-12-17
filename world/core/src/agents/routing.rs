mod paths;
mod recent;
pub(super) mod trail;

use super::{
    EnsureRepoFn, MatchFolderFn, files,
    values::{array, clean, cut, extend, string, truth},
};
use crate::{
    feeds::FactoryBinding,
    host,
    repo::{
        git_tools::{GitInfo as Info, git_info},
        match_folder,
    },
    traces::timestamps,
};
use paths::{
    PathScan, is_bare_folder, pick_work_file, resolve_with_cwd_target, resolve_without_cwd_target,
    top_folder,
};
use recent::{apply_recent_item, match_text_folder, strip_private_items};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;

#[derive(Default)]
pub(super) struct Index {
    roots: HashMap<String, String>,
    repositories: HashMap<String, String>,
    /// Position of each target in the entries the index was built from; the
    /// entries themselves are large and rebuilt on every live publish.
    pub entries: HashMap<String, usize>,
}

impl Index {
    fn insert(&mut self, info: &Info, name: &str) {
        for root in [&info.canonical_root, &info.checkout_root] {
            self.roots
                .entry(root.clone())
                .or_insert_with(|| name.into());
        }
        self.repositories
            .entry(info.repo_id.clone())
            .or_insert_with(|| name.into());
    }
    fn target(&self, i: &Info) -> Option<&String> {
        self.roots
            .get(&i.canonical_root)
            .or_else(|| self.roots.get(&i.checkout_root))
            .or_else(|| self.repositories.get(&i.repo_id))
    }
    pub fn build(entries: &[Value], configs: &[FactoryBinding]) -> Self {
        let mut index = Self::default();
        let mut ordered: Vec<_> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| truth(&e["factory"]) && !truth(&e["error"]))
            .collect();
        ordered.sort_by_key(|(_, e)| (e["kind"] == "repo", string(&e["factory"])));
        for (at, e) in ordered {
            let name = string(&e["factory"]);
            index.entries.insert(name.into(), at);
            let Some(root) = e["repoRoot"].as_str() else {
                continue;
            };
            if let Some(info) = git_info(Path::new(root)) {
                index.insert(&info, name)
            }
            index
                .roots
                .entry(files::real(Path::new(root)).to_string_lossy().into_owned())
                .or_insert_with(|| name.into());
        }
        for cfg in configs {
            for info in cfg
                .lanes
                .iter()
                .filter(|l| !l.workspace)
                .filter_map(|l| git_info(&l.checkout))
            {
                index.insert(&info, &cfg.name)
            }
        }
        index
    }
    pub fn resolve(&self, agent: &Value) -> Route {
        let cwd = string(&agent["cwd"]);
        let cwd_info = (!cwd.is_empty() && !host::is_protected_user_path(Path::new(cwd)))
            .then(|| git_info(Path::new(cwd)))
            .flatten();
        // Persisted display names are not routing authority for an explicitly scoped launch.
        let cwd_target = cwd_info.as_ref().and_then(|i| self.target(i)).cloned();
        let scan = PathScan::scan(self, agent);
        if let Some(name) = cwd_target {
            resolve_with_cwd_target(name, cwd_info, cwd, &scan)
        } else {
            resolve_without_cwd_target(cwd_info, cwd, &scan)
        }
    }
}

fn basename(raw: &str) -> Option<String> {
    Path::new(raw)
        .file_name()
        .map(|p| p.to_string_lossy().into_owned())
}

pub(super) struct Route {
    pub target: Option<String>,
    info: Option<Info>,
    from: Option<String>,
    checkout_roots: Vec<String>,
}

fn push_unique(out: &mut Vec<String>, candidate: Option<&str>) {
    if let Some(root) = candidate.filter(|s| !s.is_empty())
        && !out.iter().any(|existing| existing == root)
    {
        out.push(root.to_owned());
    }
}

fn entry_folder_names(entry: &Value) -> Vec<String> {
    array(&entry["folders"])
        .iter()
        .filter_map(|f| f["name"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Route {
    fn primary_roots(&self) -> Vec<String> {
        let mut roots = Vec::new();
        if let Some(info) = &self.info {
            push_unique(&mut roots, Some(info.checkout_root.as_str()));
        }
        roots
    }

    fn all_roots(&self, entry: &Value) -> Vec<String> {
        let mut roots = self.primary_roots();
        if let Some(info) = &self.info {
            push_unique(&mut roots, Some(info.canonical_root.as_str()));
        }
        for root in &self.checkout_roots {
            push_unique(&mut roots, Some(root.as_str()));
        }
        push_unique(&mut roots, entry["repoRoot"].as_str());
        roots
    }

    pub fn metadata(&self, entry: &Value, agent: &Value) -> Value {
        let mut data = if let Some(i) = &self.info {
            json!({
                "checkoutRoot": i.checkout_root,
                "repoRoot": i.canonical_root,
                "repoId": crate::repo::checkouts::bound_repository_id(i, Some(entry)),
                "repoName": basename(&i.canonical_root),
                "branch": i.branch,
                "worktree": i.is_worktree(),
            })
        } else {
            json!({
                "checkoutRoot": agent["cwd"],
                "repoRoot": entry["repoRoot"],
                "repoId": entry["repoId"],
                "repoName": self.target,
                "branch": null,
                "worktree": false,
            })
        };
        data["attachedTo"] = json!(self.target);
        data["routedFrom"] = json!(self.from);
        data
    }

    pub fn folders(
        &self,
        items: &mut [Value],
        entry: &Value,
        matcher: MatchFolderFn<'_>,
    ) -> Option<String> {
        let names = entry_folder_names(entry);
        if names.is_empty() {
            return None;
        }
        let roots = self.all_roots(entry);
        let mut folder = None;
        for item in items {
            if let Some(hit) = match_text_folder(item["text"].as_str(), &roots, &names, matcher) {
                item["folder"] = json!(hit);
                folder = Some(hit);
            }
        }
        folder
    }

    fn finish(&self, agent: &Value, entry: &Value, matcher: MatchFolderFn<'_>) -> Value {
        let mut recent = array(&agent["recent"]).to_vec();
        let names = entry_folder_names(entry);
        let primary = self.primary_roots();
        let roots = self.all_roots(entry);
        let mut work = (None, None);
        for item in &mut recent {
            apply_recent_item(item, &roots, &names, matcher, &mut work);
        }
        let (mut folder, mut file) = work;
        if folder.is_none()
            && file.is_none()
            && let Some(cand) = pick_work_file(array(&agent["_paths"]), &primary, &names)
                .or_else(|| pick_work_file(array(&agent["_paths"]), &roots, &names))
        {
            folder = top_folder(&cand, &names);
            if !is_bare_folder(&cand, &names) {
                file = Some(cand);
            }
        }
        let action = recent.last().and_then(|r| {
            let parts: Vec<_> = ["kind", "text"]
                .iter()
                .filter_map(|k| r[k].as_str())
                .filter(|s| !s.is_empty())
                .collect();
            (!parts.is_empty()).then(|| cut(&parts.join(": "), 140))
        });
        let mut out = clean(agent);
        if let Some(obj) = out.as_object_mut() {
            obj.remove("file");
            if let Some(ev) = obj.get_mut("healthEvidence") {
                strip_private_items(ev);
            }
        }
        extend(&mut out, self.metadata(entry, agent));
        if let Some(file) = file {
            out["file"] = json!(file);
        }
        extend(
            &mut out,
            json!({"folder":folder,"recent":recent,"action":action}),
        );
        out
    }
}

pub struct Attachment<'a> {
    pub ensure_repo: EnsureRepoFn<'a>,
    pub match_folder: MatchFolderFn<'a>,
}

/// Exclude installed tooling, internal data and vendored packages from automatic discovery.
pub(crate) fn is_internal_data_path(root: &str) -> bool {
    let path = Path::new(root);
    if host::is_protected_user_path(path) || crate::repo::homebrew::is_installation(path) {
        return true;
    }
    let parts: Vec<&str> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    if parts
        .iter()
        .any(|p| matches!(*p, ".cache" | ".Trash" | "node_modules"))
    {
        return true;
    }
    parts.windows(2).any(|w| {
        matches!(
            w,
            [".local", "share" | "state"]
                | ["Library", "Caches" | "Application Support"]
                | ["target", "review"]
        )
    })
}

type Routed<'a> = (&'a Value, Route);
fn promote<'a>(
    mut unmatched: Vec<Routed<'a>>,
    entries: &mut Vec<Value>,
    ensure: EnsureRepoFn<'_>,
) -> Vec<Routed<'a>> {
    unmatched.sort_by_key(|(a, _)| a["state"] != "working");
    let mut promoted = Index::default();
    unmatched
        .into_iter()
        .filter_map(|(a, mut route)| {
            let info = route.info.as_ref()?;
            if is_internal_data_path(&info.canonical_root) {
                return None;
            }
            let name = promoted
                .target(info)
                .cloned()
                .or_else(|| discoverable(a).then(|| ensure(entries, &info.checkout_root)))?;
            promoted.insert(info, &name);
            route.target = Some(name);
            Some((a, route))
        })
        .collect()
}

fn discoverable(agent: &Value) -> bool {
    let now = time::OffsetDateTime::now_utc();
    agent["state"] == "working"
        || agent["pid"].as_u64().is_some()
        || timestamps::parse_time(agent["lastActive"].as_str())
            .is_some_and(|at| at <= now && now - at <= time::Duration::days(30))
}

pub(super) fn promote_history(
    raw: &[Value],
    entries: &mut Vec<Value>,
    configs: &[FactoryBinding],
    ensure: EnsureRepoFn<'_>,
) {
    let index = Index::build(entries, configs);
    let roots: std::collections::BTreeSet<_> = raw
        .iter()
        .map(|a| index.resolve(a))
        .filter(|r| r.target.is_none())
        .filter_map(|r| r.info)
        .filter(|info| !is_internal_data_path(&info.canonical_root))
        .map(|info| info.checkout_root)
        .collect();
    for root in roots {
        ensure(entries, &root);
    }
}

pub fn attach_with(
    raw: &[Value],
    entries: &mut Vec<Value>,
    configs: &[FactoryBinding],
    include_unlisted: bool,
    callbacks: Attachment<'_>,
) -> Vec<Value> {
    if raw.is_empty() {
        return vec![];
    }
    let index = Index::build(entries, configs);
    let (mut matched, unmatched): (Vec<_>, _) = raw
        .iter()
        .map(|a| (a, index.resolve(a)))
        .partition(|(_, r)| r.target.is_some());
    if include_unlisted {
        matched.extend(promote(unmatched, entries, callbacks.ensure_repo))
    }
    let mut out: Vec<_> = matched
        .into_iter()
        .map(|(agent, route)| {
            let entry = entries
                .iter()
                .find(|e| e["factory"].as_str() == route.target.as_deref())
                .unwrap_or(&Value::Null);
            route.finish(agent, entry, callbacks.match_folder)
        })
        .collect();
    out.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
    out
}

fn sort_key(a: &Value) -> (bool, std::cmp::Reverse<i128>, &str, &str) {
    let active =
        timestamps::parse_time(a["lastActive"].as_str()).map_or(0, |t| t.unix_timestamp_nanos());
    (
        a["state"] != "working",
        std::cmp::Reverse(active),
        string(&a["harness"]),
        string(&a["id"]),
    )
}

pub fn attach_agents(
    raw_agents: &[Value],
    entries: &mut Vec<Value>,
    configs: &[FactoryBinding],
    include_unlisted: bool,
    ensure_repo: EnsureRepoFn<'_>,
) -> Vec<Value> {
    attach_with(
        raw_agents,
        entries,
        configs,
        include_unlisted,
        Attachment {
            ensure_repo,
            match_folder: &match_folder,
        },
    )
}

#[cfg(test)]
mod tests;
