//! Where an agent worked, half hour by half hour: the folders of the real files its tool calls named, so a search
//! pattern, a folder, a path since deleted or one in a folder the system keeps private is never taken for work.
use crate::agents::values::array;
use crate::host;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Component, Path};

/// The stretch of work counted together, as the replay places agents.
const PERIOD_MS: i64 = 30 * 60_000;
/// Folders kept per session: a busy week of half hours, without making every snapshot carry its whole history.
const KEPT: usize = 240;

/// `raw` as a real file: absolute, or relative to `cwd`, the folder the agent was working in.
pub(in crate::agents) fn real_file(raw: &str, cwd: Option<&str>) -> Option<String> {
    let path = Path::new(raw);
    let full = if path.is_absolute() {
        path.to_owned()
    } else {
        Path::new(cwd.filter(|c| !c.is_empty())?).join(path)
    };
    if host::is_protected_user_path(&full) {
        return None;
    }
    let real = std::fs::canonicalize(&full).ok().filter(|p| p.is_file())?;
    real.to_str().map(str::to_owned)
}

/// `path` relative to the checkout `root`, when it lies inside it.
pub(in crate::agents) fn within(path: &str, root: &str) -> Option<String> {
    let clean_p = super::paths::clean_path(path);
    let clean_r = super::paths::clean_path(root);
    let rel = Path::new(&clean_p).strip_prefix(&clean_r).ok()?;
    let mut parts = Vec::new();
    for c in rel.components() {
        let Component::Normal(part) = c else {
            return None;
        };
        parts.push(part.to_str()?);
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// For each half hour, the folders whose files an agent named, when it first did, and how often.
#[derive(Default)]
pub(in crate::agents) struct Trail {
    seen: HashMap<(String, String), Option<String>>,
    items: Vec<(i64, String, u64)>,
}

impl Trail {
    pub fn push(&mut self, at: Option<i64>, raw: &str, cwd: Option<&str>) {
        let Some(at) = at else { return };
        let key = (cwd.unwrap_or_default().to_owned(), raw.to_owned());
        let file = self
            .seen
            .entry(key)
            .or_insert_with(|| real_file(raw, cwd))
            .clone();
        let Some(dir) = file
            .as_deref()
            .and_then(|f| Path::new(f).parent()?.to_str())
        else {
            return;
        };
        let same = self
            .items
            .iter_mut()
            .rev()
            .take_while(|(t, ..)| t / PERIOD_MS == at / PERIOD_MS)
            .find(|(_, d, _)| d == dir);
        match same {
            Some((.., n)) => *n += 1,
            None => self.items.push((at, dir.to_owned(), 1)),
        }
    }
    pub fn json(&self) -> Value {
        let from = self.items.len().saturating_sub(KEPT);
        json!(
            self.items[from..]
                .iter()
                .map(|(at, d, n)| json!([at, d, n]))
                .collect::<Vec<_>>()
        )
    }
}

/// A folder of the checkout and the one below it: the building a file in `dir` is in.
fn building(dir: &str) -> String {
    dir.split('/').take(2).collect::<Vec<_>>().join("/")
}

/// Where an agent worked in the checkout `root`: from the first file it named in each half hour, the building it named
/// files in most. Only buildings in the town's own `folders` count when it has any: a half hour spent on build output
/// or run data alone leaves the agent at the code it last worked on.
pub(in crate::agents) fn work_trail(trail: &Value, root: &str, folders: &[&str]) -> Vec<Value> {
    let items: Vec<(i64, String, u64)> = array(trail)
        .iter()
        .filter_map(|i| {
            Some((
                i[0].as_i64()?,
                building(&within(i[1].as_str()?, root)?),
                i[2].as_u64()?,
            ))
        })
        .collect();
    let known = |b: &str| folders.contains(&b.split('/').next().unwrap_or_default());
    let mut out: Vec<Value> = vec![];
    for period in items.chunk_by(|a, b| a.0 / PERIOD_MS == b.0 / PERIOD_MS) {
        let prefer = period.iter().any(|(_, b, _)| known(b));
        if !prefer && !folders.is_empty() {
            continue;
        }
        let mut counts: Vec<(&str, u64)> = vec![];
        for (_, b, n) in period.iter().filter(|(_, b, _)| !prefer || known(b)) {
            match counts.iter_mut().find(|(c, _)| c == b) {
                Some((_, total)) => *total += n,
                None => counts.push((b, *n)),
            }
        }
        let busiest = counts.iter().fold(None, |best: Option<&(&str, u64)>, c| {
            Some(best.filter(|b| b.1 >= c.1).unwrap_or(c))
        });
        if let Some((b, _)) = busiest
            && out.last().is_none_or(|last| last[1] != *b)
        {
            out.push(json!([period[0].0, b]))
        }
    }
    out
}
