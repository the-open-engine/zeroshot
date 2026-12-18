//! One attachment rule for complete snapshots and lightweight live run discovery.
use super::entries::{claimed_run_ids, discoverable_root, ensure_repo_entry, text};
use super::schema::{self, Expedition, Steering};
use crate::{
    feeds::{self, FactoryBinding},
    host, repo,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

/// Factory control, assigned lane, and operation runs have their own presentation.
pub(super) fn eligible_expedition(
    run: &Value,
    configs: &[FactoryBinding],
    claimed_runs: &BTreeSet<String>,
) -> bool {
    let id = text(run, "runId");
    !id.is_empty()
        && host::is_active(run)
        && !claimed_runs.contains(id)
        && !configs.iter().any(|cfg| {
            !cfg.title_prefix.is_empty() && text(run, "title").starts_with(&cfg.title_prefix)
        })
}

pub(super) struct ExpeditionRoute<'a> {
    cwd: Option<&'a str>,
    pub root: Option<String>,
    attached: Option<String>,
    repo_id: Option<String>,
    /// Routed by `source.repository` alone: the run has no local checkout of its own.
    remote: bool,
}

impl<'a> ExpeditionRoute<'a> {
    pub fn resolve(run: &'a Value, configs: &[FactoryBinding], entries: &[Value]) -> Self {
        let cwd = run["workspace"]["localDirectory"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or(run["cwd"].as_str());
        // repo_root reads the checkout's filesystem markers. In particular, a
        // displayed linked worktree must retain its own root, not the common repo.
        let local = cwd
            .map(host::expand_tilde)
            .filter(|p| !host::is_protected_user_path(p))
            .and_then(|p| repo::repo_root(&p));
        let remote = local.is_none();
        // Runs started from a repository report no local folder; replay uses the same rule.
        let root = local.or_else(|| repo::checkouts::source_root(run, entries));
        let remote = remote && root.is_some();
        let attached = attached_to(configs, run, root.as_deref(), entries);
        let repo_id = run["repoId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                let info = root
                    .as_deref()
                    .and_then(|r| repo::git_tools::git_info(Path::new(r)))?;
                let entry = entries
                    .iter()
                    .find(|e| e["factory"].as_str() == attached.as_deref());
                Some(repo::checkouts::bound_repository_id(&info, entry))
            });
        Self {
            cwd,
            root,
            attached,
            repo_id,
            remote,
        }
    }

    pub fn target<'e>(&self, entries: &'e [Value]) -> Option<&'e Value> {
        let name = self.attached.as_deref()?;
        let mut matching = entries.iter().filter(|item| {
            item.get("error").is_none()
                && item["factory"] == name
                && self
                    .repo_id
                    .as_ref()
                    .is_none_or(|id| item["repoId"].is_null() || item["repoId"] == *id)
        });
        let first = matching.next()?;
        matching.next().is_none().then_some(first)
    }

    pub fn snapshot(&self, run: &Value) -> Value {
        let id = text(run, "runId");
        let title = run["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| id.chars().take(12).collect());
        let repo_name = self
            .root
            .as_deref()
            .and_then(|r| Path::new(r).file_name()?.to_str());
        let safe_cwd = self
            .cwd
            .filter(|s| !host::is_protected_user_path(&host::expand_tilde(s)));
        repo::checkouts::with_identity(
            schema::value(Expedition {
                run: id.into(),
                title,
                started: run["started"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| Some(host::fmt_iso_secs(host::run_start(id)))),
                cwd: self.cwd.map(str::to_owned),
                repo_root: self.root.clone(),
                repo_id: self.repo_id.clone(),
                repo_name: repo_name.map(str::to_owned),
                pr_url: schema::field(&run["prUrl"]),
                steering: Some(Steering {
                    can_send: Some(false),
                    can_stop: Some(false),
                    ..Default::default()
                }),
                attached_to: self.attached.clone(),
                // The repository's checkout places the run, but its branch and pull
                // requests belong to another worktree. Explicit null: no usable checkout.
                checkout_root: self.remote.then_some(None),
                folders: Some(vec![]),
                ..Default::default()
            }),
            safe_cwd,
        )
    }
}

fn attached_to(
    configs: &[FactoryBinding],
    run: &Value,
    root: Option<&str>,
    entries: &[Value],
) -> Option<String> {
    if let Some(id) = run["repoId"].as_str().filter(|id| !id.is_empty()) {
        let mut matching = entries.iter().filter(|item| item["repoId"] == id);
        let first = matching.next()?;
        return if matching.next().is_none() {
            Some(text(first, "factory").to_owned())
        } else {
            let mut named = entries
                .iter()
                .filter(|item| item["repoId"] == id && item["factory"] == run["attachedTo"]);
            let first = named.next()?;
            named
                .next()
                .is_none()
                .then(|| text(first, "factory").to_owned())
        };
    }
    if let Some(explicit) = run["attachedTo"].as_str().filter(|s| !s.is_empty()) {
        let mut matching = entries.iter().filter(|item| item["factory"] == explicit);
        if matching.next().is_some() {
            return matching.next().is_none().then(|| explicit.to_owned());
        }
    }
    let mut lanes = configs.iter().filter(|cfg| {
        cfg.lanes.iter().any(|lane| {
            !lane.workspace
                && root.is_some_and(|root| repo::repo_root(&lane.checkout).as_deref() == Some(root))
        })
    });
    if let Some(cfg) = lanes.next()
        && lanes.next().is_none()
    {
        let mut matching = entries.iter().filter(|item| item["factory"] == cfg.name);
        if matching.next().is_some() && matching.next().is_none() {
            return Some(cfg.name.clone());
        }
    }
    if let Some(repo_slug) = run
        .pointer("/source/repository")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let needle = repo_slug.to_ascii_lowercase();
        let mut matching = entries.iter().filter(|item| {
            item["webUrl"]
                .as_str()
                .and_then(|u| repo::git_tools::normalize_slug(u, None))
                .is_some_and(|slug| slug.trim_end_matches('/').eq_ignore_ascii_case(&needle))
        });
        // A hostless slug cannot choose between servers; a known checkout can.
        if let Some(found) = matching.next()
            && matching.next().is_none()
        {
            return Some(text(found, "factory").to_owned());
        }
    }
    let root = root?;
    let canonical = repo::checkouts::canonical_root(root);
    let mut matching = entries
        .iter()
        .filter(|item| item["repoRoot"] == root || item["repoRoot"] == canonical);
    let first = matching.next()?;
    matching
        .next()
        .is_none()
        .then(|| text(first, "factory").to_owned())
}

fn expedition(
    run: &Value,
    traceable_ids: &BTreeSet<String>,
    metadata: &super::metadata::SnapshotMetadata,
    entries: &[Value],
    unlisted: bool,
    target: &feeds::RunTarget,
) -> Option<Value> {
    let id = text(run, "runId");
    let route = ExpeditionRoute::resolve(run, &metadata.configs, entries);
    if !unlisted && route.target(entries).is_none() {
        return None;
    }
    let mut exp = route.snapshot(run);
    if traceable_ids.contains(id) {
        let seen = feeds::zeroshot_logs::run_activity(id, &target.on(host::default_host()));
        metadata.project_expedition(&mut exp, &seen);
    } else {
        metadata.project_expedition(&mut exp, run);
    }
    Some(exp)
}

pub(super) fn expeditions(
    runs: &[Value],
    traceable_ids: &BTreeSet<String>,
    metadata: &super::metadata::SnapshotMetadata,
    entries: &mut Vec<Value>,
    unlisted: bool,
    target: &feeds::RunTarget,
) -> Vec<Value> {
    let claimed = claimed_run_ids(entries);
    let active: Vec<&Value> = runs
        .iter()
        .filter(|run| eligible_expedition(run, &metadata.configs, &claimed))
        .collect();
    let snapshot_entries = entries.as_slice();
    let mut found: Vec<Value> = std::thread::scope(|s| {
        let handles: Vec<_> = active
            .into_iter()
            .map(|run| {
                s.spawn(move || {
                    expedition(
                        run,
                        traceable_ids,
                        metadata,
                        snapshot_entries,
                        unlisted,
                        target,
                    )
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok().flatten())
            .collect()
    });
    if !unlisted {
        return found;
    }
    for exp in &mut found {
        if exp["attachedTo"].is_null()
            && let Some(root) = discoverable_root(exp)
        {
            exp["attachedTo"] = json!(ensure_repo_entry(entries, root));
            exp["folders"] = json!([]);
            exp["settlement"] = Value::Null;
        }
    }
    found
}

/// Project feed-only runs (active and completed) into `expeditionTimeline` records so
/// hosted factory executions appear in both live and replay Foundry views without local tracing.
pub(super) fn feed_expedition_timeline(
    runs: &[Value],
    traceable_ids: &BTreeSet<String>,
    metadata: &super::metadata::SnapshotMetadata,
    entries: &[Value],
) -> Vec<Value> {
    let mut out = Vec::new();
    for run in runs {
        let id = text(run, "runId");
        if id.is_empty() || traceable_ids.contains(id) {
            continue;
        }
        let route = ExpeditionRoute::resolve(run, &metadata.configs, entries);
        if route.target(entries).is_none() {
            continue;
        }
        let mut exp = route.snapshot(run);
        metadata.project_expedition(&mut exp, run);
        for field in [
            "startedMs",
            "ended",
            "endedAt",
            "endedMs",
            "state",
            "outcome",
            "steps",
        ] {
            if let Some(value) = run.get(field)
                && !value.is_null()
            {
                exp[field] = value.clone();
            }
        }
        out.push(exp);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_slug_routes_runs_to_any_forge() {
        for url in [
            "https://github.com/Team/Repo",
            "https://gitlab.com/Team/Group/Repo",
            "https://bitbucket.org/Team/Repo",
            "https://codeberg.org/Team/Repo",
            "https://forge.example/Team/Repo",
        ] {
            let slug = repo::git_tools::normalize_slug(url, None).unwrap();
            let run = json!({"source": {"repository": slug}});
            let entries = vec![json!({"factory":"display-name", "webUrl":url})];
            assert_eq!(
                attached_to(&[], &run, None, &entries).as_deref(),
                Some("display-name"),
                "{url}"
            );
        }
    }
}
