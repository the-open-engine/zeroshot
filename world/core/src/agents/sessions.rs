use super::history::SessionCache;
use super::{
    files,
    observations::{MIN, bursts},
    parsing,
    routing::trail::Trail,
    values::{array, cut, first, string, tail},
};
use crate::agents::harnesses::{Descriptor, Format, LocatedTranscript};
use crate::{feeds::FactoryBinding, traces::timestamps::parse_ms};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const GRAPH_PROMPT: &str = "execute this graph node using the shared workspace";

#[derive(Default)]
struct Session {
    times: Vec<i64>,
    paths: Vec<String>,
    trail: Trail,
    title: Option<String>,
    /// 0 for no title, 1 for the opening prompt, then the ranks of `transcript::claude_title`.
    title_rank: u8,
    prompted: bool,
    graph_prompt: bool,
    cwd: Option<String>,
    model: Option<String>,
    edits: parsing::Edits,
}

impl Session {
    /// The files a tool call (its name and arguments) at `at`, run in `cwd`, names, and the lines it edits.
    fn tool(&mut self, (name, args): (&Value, &Value), at: Option<i64>, cwd: Option<&str>) {
        self.edits.push(at, string(name), args);
        for p in parsing::named_files(args) {
            self.trail.push(at, &p, cwd);
            if Path::new(&p).is_absolute() {
                self.paths.push(p)
            }
        }
    }
    fn claude(&mut self, v: Value) {
        if self.cwd.as_ref().is_none_or(String::is_empty) {
            self.cwd = v["cwd"].as_str().map(str::to_owned)
        }
        let msg = &v["message"];
        if self.model.as_ref().is_none_or(String::is_empty) {
            self.model = msg["model"].as_str().map(str::to_owned)
        }
        let ty = string(&v["type"]);
        if matches!(ty, "user" | "assistant") {
            self.times.extend(parse_ms(&v["timestamp"]))
        }
        self.apply_claude_title(ty, &v);
        if ty == "assistant" {
            self.apply_claude_tools(&v, msg);
        }
    }
    fn apply_claude_title(&mut self, ty: &str, v: &Value) {
        let Some((rank, title)) = claude_title(ty, v) else {
            return;
        };
        if rank == 1 && !self.prompted {
            self.prompted = true;
            self.graph_prompt = title.to_lowercase().contains(GRAPH_PROMPT);
        }
        // The opening prompt names the session until the session is given a real name.
        if rank > self.title_rank || (rank > 1 && rank == self.title_rank) {
            self.title = Some(title);
            self.title_rank = rank;
        }
    }
    fn apply_claude_tools(&mut self, v: &Value, msg: &Value) {
        let at = parse_ms(&v["timestamp"]);
        let cwd = v["cwd"].as_str().map(str::to_owned).or(self.cwd.clone());
        for b in array(&msg["content"])
            .iter()
            .filter(|b| b["type"] == "tool_use")
        {
            self.tool((&b["name"], &b["input"]), at, cwd.as_deref())
        }
    }
    fn agy(&mut self, v: Value) {
        let at = parse_ms(first(&[&v["created_at"], &v["timestamp"]]));
        self.times.extend(at);
        if self.title.is_none() {
            self.title = parsing::user_request(&v).filter(|s| !parsing::internal_prompt(s))
        }
        for c in array(&v["tool_calls"]) {
            self.tool(
                (&c["name"], first(&[&c["args"], &c["arguments"]])),
                at,
                None,
            )
        }
    }
    fn codex(&mut self, v: Value) {
        let at = parse_ms(&v["timestamp"]);
        self.times.extend(at);
        let payload = &v["payload"];
        if let Some(cwd) = payload["cwd"].as_str() {
            self.cwd = Some(cwd.to_owned())
        }
        if matches!(
            string(&payload["type"]),
            "function_call" | "custom_tool_call"
        ) {
            let cwd = self.cwd.clone();
            self.tool(
                (
                    &payload["name"],
                    first(&[&payload["arguments"], &payload["input"]]),
                ),
                at,
                cwd.as_deref(),
            )
        }
    }
    fn finish(self, d: &Descriptor) -> Option<Value> {
        let start = self.times.iter().min()?;
        let end = self.times.iter().max()?;
        let fallback = format!("{} session", d.name);
        let title_fallback = self.title.as_ref().is_none_or(|s| s.trim().is_empty());
        let mut row = json!({
            "_titleFallback": title_fallback,
            "harness": d.id,
            "label": d.label,
            "title": parsing::clean_title(&json!(self.title), &fallback),
            "cwd": self.cwd,
            "model": self.model,
            "startedMs": start,
            "endedMs": end,
            "spans": bursts(self.times),
            "_paths": tail(&json!(self.paths), 40),
            "_trail": self.trail.json(),
        });
        super::values::extend(&mut row, self.edits.fields());
        Some(row)
    }
}

fn claude_title(ty: &str, v: &Value) -> Option<(u8, String)> {
    if let Some((rank, title)) = super::transcript::claude_title(v) {
        return Some((rank, title.to_owned()));
    }
    if ty != "user" {
        return None;
    }
    let content = &v["message"]["content"];
    let text = content.as_str().or_else(|| {
        array(content)
            .iter()
            .filter(|b| b["type"] == "text")
            .find_map(|b| b["text"].as_str())
    })?;
    Some((1, parsing::request(text)))
}

pub(super) fn claude(p: &Path, d: &Descriptor) -> Option<Value> {
    let mut s = Session::default();
    files::each_line(p, |v| s.claude(v));
    if s.graph_prompt {
        return None;
    }
    s.finish(d)
}

pub(super) fn agy(p: &Path, d: &Descriptor) -> Option<Value> {
    let mut s = Session::default();
    files::each_line(p, |v| s.agy(v));
    s.finish(d)
}

fn codex_spans(p: &Path) -> Option<Value> {
    let mut s = Session::default();
    files::each_line(p, |v| s.codex(v));
    (!s.times.is_empty()).then(|| {
        let mut row = json!({"spans":bursts(s.times),"_paths":tail(&json!(s.paths),40),"_trail":s.trail.json()});
        super::values::extend(&mut row, s.edits.fields());
        row
    })
}

/// Project-folder fragments for everything inside the folders that hold the repositories: their worktrees
/// and the scratch folders named after them. The home folder and anything above it holds far more than
/// repositories, so a repository kept directly in it brings in only its own project folder.
fn beside_roots(home: &Path, roots: &BTreeSet<PathBuf>) -> BTreeSet<String> {
    roots
        .iter()
        .filter_map(|p| p.parent())
        .filter(|parent| !home.starts_with(parent))
        .filter_map(|parent| parent.to_str())
        .map(|parent| format!("{}-", parsing::project_dir(parent)))
        .collect()
}

pub(super) fn message_files(
    location: (&Path, &Descriptor),
    entries: &[Value],
    configs: &[FactoryBinding],
    cutoff: f64,
    all_projects: bool,
) -> Vec<LocatedTranscript> {
    let (home, descriptor) = location;
    let mut roots: BTreeSet<_> = entries
        .iter()
        .filter_map(|e| e["repoRoot"].as_str())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect();
    roots.extend(
        roots
            .iter()
            .filter_map(|p| p.parent().map(Path::to_owned))
            .collect::<Vec<_>>(),
    );
    roots.extend(
        configs
            .iter()
            .flat_map(|c| &c.lanes)
            .filter(|l| !l.workspace)
            .map(|l| l.checkout.clone()),
    );
    let wanted: BTreeSet<_> = roots
        .iter()
        .filter_map(|p| p.to_str())
        .map(parsing::project_dir)
        .collect();
    let beside = beside_roots(home, &roots);
    let own: BTreeSet<_> = entries
        .iter()
        .filter_map(|e| e["repoRoot"].as_str())
        .map(parsing::project_dir)
        .collect();
    let locations = descriptor.transcript.scoped_paths(home, |cwd| {
        all_projects || wanted.contains(cwd) || beside.iter().any(|p| cwd.contains(p.as_str()))
    });
    let (repositories, others): (Vec<_>, Vec<_>) = locations
        .into_iter()
        .partition(|location| location.cwd.as_ref().is_some_and(|cwd| own.contains(cwd)));
    // Sessions started in a repository itself come first. Worktrees, lane checkouts and scratch folders
    // share what is left in rounds, so a folder that automation fills cannot take every place.
    let limit = super::history::TIMELINE_SESSIONS;
    let mut kept = files::latest(repositories, cutoff, limit);
    let rest = limit - kept.len();
    kept.extend(files::latest_shared(others, cutoff, rest, |location| {
        location.cwd.clone()
    }));
    kept
}

fn codex_allowed(row: &Value) -> bool {
    let cwd = string(&row["cwd"]).to_lowercase();
    let temp = cwd.contains("-graph-")
        && ["/tmp/", "/var/folders/", "zeroshot-graph-"]
            .iter()
            .any(|s| cwd.contains(s));
    let title = string(&row["title"]);
    !temp
        && !string(&row["id"]).is_empty()
        && !title.to_lowercase().contains(GRAPH_PROMPT)
        && !parsing::internal_prompt(title)
}

pub(super) fn codex(
    home: &Path,
    d: &Descriptor,
    cutoff: f64,
    cache: &mut super::history::SessionCache,
) -> Vec<Value> {
    super::thread_store::history_threads(home, d, cutoff)
        .iter()
        .filter(|r| codex_allowed(r))
        .filter_map(|r| {
            let end = parse_ms(&r["updated_at"]).filter(|n| *n >= (cutoff * 1000.0) as i64)?;
            let start = parse_ms(&r["created_at"])
                .filter(|n| *n != 0)
                .unwrap_or(end);
            let extra = r["rollout_path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .filter(|s| !crate::host::is_protected_user_path(Path::new(s)))
                .and_then(|s| cache.parse(Path::new(s), d.format, codex_spans))
                .unwrap_or_else(|| {
                    json!({
                        "spans": [[start, end.max(start.saturating_add(MIN))]],
                        "_paths": [],
                    })
                });
            let mut row = json!({
                "id": format!("{}:{}", d.id, cut(string(&r["id"]), 16)),
                "harness": d.id,
                "label": d.label,
                "title": parsing::clean_title(first(&[&r["name"], &r["title"]]), &format!("{} thread", d.name)),
                "cwd": r["cwd"],
                "model": r["model"],
                "startedMs": start,
                "endedMs": end,
                "spans": extra["spans"],
                "_paths": extra["_paths"],
                "_trail": extra["_trail"],
            });
            parsing::copy_edit_fields(&extra, &mut row);
            Some(row)
        })
        .collect()
}

pub(super) fn collect(
    d: &Descriptor,
    home: &Path,
    cutoff: f64,
    cache: &mut SessionCache,
    scope: (&[Value], &[FactoryBinding], bool),
) -> Vec<Value> {
    let mut rows: Vec<Value> = match d.format {
        Format::Threads => codex(home, d, cutoff, cache),
        Format::Messages => message_files((home, d), scope.0, scope.1, cutoff, scope.2)
            .iter()
            .filter_map(|p| cache.parse_session(p, d.format, |p| claude(p, d)))
            .collect(),
        Format::Planner => {
            let titles = super::transcript::conversation_titles(home, d);
            files::latest(
                d.transcript.scoped_paths(home, |_| true),
                cutoff,
                super::history::TIMELINE_SESSIONS,
            )
            .iter()
            .filter_map(|p| {
                let mut row = cache.parse_session(p, d.format, |p| agy(p, d))?;
                // The generated title is read fresh, so the parse cache never holds a stale name.
                if let Some(title) = p.session.as_ref().and_then(|id| titles.get(id)) {
                    row["_titleFallback"] = json!(false);
                    row["title"] = json!(parsing::clean_title(
                        &json!(title),
                        &format!("{} session", d.name)
                    ));
                }
                Some(row)
            })
            .collect()
        }
        _ => super::recent_sessions::collect(d, home, cutoff, cache),
    };
    for row in &mut rows {
        if row["_titleFallback"] == true {
            row["title"] = json!(format!("{} session", d.name));
        }
    }
    rows
}

#[cfg(test)]
mod tests;
