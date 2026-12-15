//! A first-parent replay follows one branch of land through merges. Git emits a
//! delete and an add for moves, so both addresses survive in the union tree.
use super::super::{git_tools::git_text, loc};
use super::metrics::{self, Measured};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub type States = Vec<(i64, i8)>; // Unix milliseconds, tier (-1 means absent).
#[derive(Clone, Default)]
pub struct Parcel {
    pub importers: Option<usize>,
    pub states: States,
    pub loc: i64,
}
pub type Parcels = BTreeMap<String, Parcel>;
pub type LiveMap = BTreeMap<String, (i8, i64)>;
pub const LIVE: i64 = 8_640_000_000_000_000;
const BANDS: [i64; 6] = [12, 40, 100, 300, 900, 2400];

pub fn tier(raw: i64, previous: i8) -> i8 {
    if previous < 0 {
        return BANDS.partition_point(|&edge| raw >= edge) as i8;
    }
    let mut i = previous as usize;
    while i < BANDS.len() && raw * 100 >= BANDS[i] * 115 {
        i += 1;
    }
    while i > 0 && raw * 100 < BANDS[i - 1] * 85 {
        i -= 1;
    }
    i as i8
}

fn update(states: &mut States, at: i64, raw: Option<i64>) {
    let last = states.last().map_or(-1, |v| v.1);
    let next = raw.map_or(-1, |n| tier(n, last));
    if next != last {
        states.push((at, next));
    }
}

fn objects<'a>(
    log: &'a str,
    excluded: &BTreeSet<String>,
) -> BTreeMap<&'a str, Vec<(i64, &'a str)>> {
    let mut out = BTreeMap::<_, Vec<_>>::new();
    let mut at = 0;
    let mut fields = log.split('\0');
    while let Some(field) = fields.next() {
        let field = field.trim_start_matches('\n');
        if let Some(stamp) = field.strip_prefix('t') {
            // Author clocks can go backwards. Keep ancestry ordered.
            at = at.max(stamp.parse::<i64>().unwrap_or_default() * 1000);
        } else if let Some(meta) = field.strip_prefix(':') {
            let Some(path) = fields.next() else { break };
            if excluded.contains(path) || !loc::village_path(path) {
                continue;
            }
            let mut values = meta.split_whitespace();
            let mode = values.nth(1).unwrap_or_default();
            let oid = values.nth(1).unwrap_or_default();
            out.entry(path)
                .or_default()
                .push((at, if mode.starts_with("100") { oid } else { "" }));
        }
    }
    out
}

pub fn committed(root: &str, head: &str) -> Option<Parcels> {
    let log = git_text(
        root,
        &[
            "log",
            "--reverse",
            "--first-parent",
            "--diff-merges=first-parent",
            "--root",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "-z",
            "--format=t%at",
            head,
        ],
        120,
    )?;
    let ignored = git_text(root, &["ls-files", "-ci", "-z", "--exclude-standard"], 15)?;
    let ignored = ignored.split('\0').map(str::to_owned).collect();
    let paths = objects(&log, &ignored);
    let names = paths.keys().map(|&s| s.to_owned()).collect::<Vec<_>>();
    let attrs = loc::gitattributes_rules(root, &names, Some(head));
    let paths = paths
        .into_iter()
        .filter(|(p, _)| !attrs.excluded.contains(*p))
        .collect::<Vec<_>>();
    let ids = paths
        .iter()
        .flat_map(|(_, history)| history.iter().map(|v| v.1))
        .filter(|s| !s.is_empty())
        .collect();
    let sizes = metrics::blobs(root, ids)?;
    let mut parcels = BTreeMap::new();
    for (path, history) in paths {
        let mut states = vec![];
        let mut loc = 0;
        for (at, oid) in history {
            let measured = sizes.get(oid).copied();
            update(&mut states, at, measured.map(|m| m.metric));
            loc = measured.map_or(0, |m| m.loc);
        }
        if !states.is_empty() {
            parcels.insert(
                path.to_owned(),
                Parcel {
                    states,
                    loc,
                    importers: None,
                },
            );
        }
    }
    Some(parcels)
}

/// Fast current-HEAD tree snapshot (`git ls-tree -r -l -z`) so zooming unfolds in ~15ms
/// while full Git history replay backfills in the background.
pub fn head_snapshot(root: &str, head: &str) -> Option<Parcels> {
    let raw = git_text(root, &["ls-tree", "-r", "-l", "-z", head], 15)?;
    let mut parcels = BTreeMap::new();
    for entry in raw.split('\0') {
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        if !loc::village_path(path) {
            continue;
        }
        let mut fields = meta.split_whitespace();
        let _mode = fields.next();
        if fields.next() != Some("blob") {
            continue;
        }
        let _oid = fields.next();
        let bytes = fields
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let est_loc = bytes.div_ceil(38).clamp(1, 100_000) as i64;
        parcels.insert(
            path.to_owned(),
            Parcel {
                importers: None,
                states: vec![(0, tier(est_loc, -1))],
                loc: est_loc,
            },
        );
    }
    Some(parcels)
}

fn local_file(path: &Path, root: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_file())
        && path.canonicalize().is_ok_and(|p| p.starts_with(root))
}

pub fn working(root: &str, head: &str) -> Option<Vec<(String, Option<Measured>)>> {
    // Diff against the checkout's own HEAD so commits on origin/main that are
    // not yet checked out locally never mark remote directories as deleted.
    let local_head = super::super::settlement::git_head(root, "HEAD");
    let diff_ref = local_head.as_deref().unwrap_or(head);
    let changed = git_text(
        root,
        &["diff", "--name-only", "--no-renames", "-z", diff_ref],
        20,
    )?;
    let new = git_text(
        root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        20,
    )?;
    let names: BTreeSet<_> = [changed, new]
        .iter()
        .flat_map(|s| s.split('\0'))
        .filter(|p| loc::village_path(p))
        .map(str::to_owned)
        .collect();
    let names: Vec<_> = names.into_iter().collect();
    let attrs = loc::selected_attributes(root, &names, None);
    let ignored = git_text(root, &["ls-files", "-ci", "-z", "--exclude-standard"], 15)?;
    let ignored: BTreeSet<_> = ignored.split('\0').collect();
    let base = Path::new(root).canonicalize().ok()?;
    let mut out = vec![];
    for name in names {
        let file = base.join(&name);
        // A worktree can replace a tracked parent directory with a symlink.
        let value = if !attrs.excluded.contains(&name)
            && !ignored.contains(name.as_str())
            && local_file(&file, &base)
        {
            metrics::file_measured(&file)?
        } else {
            None
        };
        out.push((name, value));
    }
    Some(out)
}

fn worktree_metric(file: &super::ActiveFile, canonical: &str) -> Option<Measured> {
    use crate::repo::git_tools::git_info;
    let dir = Path::new(&file.checkout);
    let rel = Path::new(&file.path);
    if !rel
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
        || !loc::village_path(&file.path)
    {
        return None;
    }
    let info = git_info(dir)?;
    if info.canonical_root != canonical || !local_file(&dir.join(rel), &dir.canonicalize().ok()?) {
        return None;
    }
    let tracked = git_text(
        &file.checkout,
        &[
            "--literal-pathspecs",
            "ls-files",
            "-co",
            "-z",
            "--exclude-standard",
            "--",
            &file.path,
        ],
        5,
    )?;
    if tracked.trim_end_matches('\0') != file.path {
        return None;
    }
    let attrs = loc::selected_attributes(&file.checkout, std::slice::from_ref(&file.path), None);
    if attrs.excluded.contains(&file.path) {
        return None;
    }
    metrics::file_measured(&dir.join(rel)).flatten()
}

pub fn include_worktree_files(
    root: &str,
    agents: &[super::ActiveFile],
    committed: &Parcels,
    changes: &mut Vec<(String, Option<Measured>)>,
) {
    if agents.is_empty() {
        return;
    }
    let Some(info) = crate::repo::git_tools::git_info(Path::new(root)) else {
        return;
    };
    let mut added = BTreeMap::<String, Measured>::new();
    for file in agents {
        if committed
            .get(&file.path)
            .and_then(|p| p.states.last())
            .is_some_and(|s| s.1 >= 0)
        {
            continue;
        }
        if let Some(measured) = worktree_metric(file, &info.canonical_root) {
            added
                .entry(file.path.clone())
                .and_modify(|cur| {
                    if measured.metric > cur.metric {
                        *cur = measured;
                    }
                })
                .or_insert(measured);
        }
    }
    // Canonical worktree edits take precedence when both checkouts contain the file.
    added.retain(|path, _| !changes.iter().any(|c| c.0 == *path));
    changes.extend(added.into_iter().map(|(path, m)| (path, Some(m))));
}

pub fn live_tiers(
    committed: &Parcels,
    changes: Vec<(String, Option<Measured>)>,
    previous: &LiveMap,
) -> LiveMap {
    changes
        .into_iter()
        .map(|(path, measured)| {
            let base = previous
                .get(&path)
                .map(|v| v.0)
                .or_else(|| committed.get(&path)?.states.last().map(|s| s.1))
                .unwrap_or(-1);
            let next = measured.map_or((-1, 0), |m| (tier(m.metric, base), m.loc));
            (path, next)
        })
        .collect()
}

pub fn overlay(paths: &mut Parcels, changes: &LiveMap) {
    for (path, &(tier, loc)) in changes {
        let parcel = paths.entry(path.clone()).or_default();
        // Replay uses this marker to exclude checkout counts from the last
        // committed frame, even when an edit leaves the building the same size.
        if parcel.states.last().map_or(-1, |s| s.1) != tier || parcel.loc != loc {
            parcel.states.push((LIVE, tier));
        }
        parcel.loc = loc;
    }
    paths.retain(|_, parcel| !parcel.states.is_empty());
}
