use super::factory::state;
use super::records::{array, copy_run_evidence, cut, extend, first, string, title_owner};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

fn enrich(group: &mut Value, traces: &Map<String, Value>, claimed: &mut BTreeSet<String>) {
    let Some(jobs) = group["jobs"].as_array_mut() else {
        return;
    };
    for job in jobs {
        let mut runs = array(&job["runs"]).to_vec();
        for r in &mut runs {
            let id = string(&r["id"]);
            claimed.insert(id.into());
            if let Some(tr) = traces.get(id) {
                extend(
                    r,
                    json!({
                        "started": tr["started"],
                        "ended": tr["ended"],
                        "outcome": tr["outcome"],
                        "steps": tr["steps"],
                    }),
                );
                r["state"] = state(tr);
                copy_run_evidence(r, tr);
            }
        }
        job["runs"] = json!(runs)
    }
}

pub(super) fn matches_workflow(title: &str, name: &str) -> bool {
    let w = name.to_lowercase();
    title == w
        || title
            .strip_prefix(&w)
            .is_some_and(|s| s.starts_with([' ', '/', ':']))
        || title.contains(&format!(" {w} job "))
}

pub(crate) fn matches_any_workflow(title: &str, entries: &[Value]) -> bool {
    let low = title.to_lowercase();
    entries
        .iter()
        .flat_map(|entry| array(&entry["operations"]["workflows"]))
        .filter_map(|group| group["name"].as_str())
        .filter(|name| !name.is_empty())
        .any(|name| matches_workflow(&low, name))
}

fn historical(id: &str, title: &str, tr: &Value) -> Value {
    let st = state(tr);
    let mut run = json!({"id":id, "title":title, "state":st, "steps":tr["steps"], "started":tr["started"], "ended":tr["ended"], "outcome":tr["outcome"]});
    copy_run_evidence(&mut run, tr);
    json!({
        "id": format!("run-{}", cut(id, 8)),
        "state": st,
        "historical": true,
        "scheduled": tr["started"],
        "started": tr["started"],
        "finished": tr["ended"],
        "runs": [run],
    })
}

type Groups = Vec<(String, usize, usize)>;
fn owners(
    entries: &mut [Value],
    traces: &Map<String, Value>,
    claimed: &mut BTreeSet<String>,
) -> Groups {
    let mut owners = Groups::new();
    for (i, e) in entries.iter_mut().enumerate() {
        let Some(groups) = e
            .pointer_mut("/operations/workflows")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        for (j, g) in groups.iter_mut().enumerate() {
            owners.push((string(&g["name"]).into(), i, j));
            enrich(g, traces, claimed)
        }
    }
    owners
}

pub(super) fn backfill(
    entries: &mut [Value],
    runs: &[Value],
    traces: &Map<String, Value>,
) -> BTreeSet<String> {
    let mut claimed = entries
        .iter()
        .flat_map(|entry| array(&entry["runTimeline"]))
        .filter_map(|run| run["id"].as_str().map(str::to_owned))
        .collect();
    let mut groups = owners(entries, traces, &mut claimed);
    groups.sort_by_key(|(name, _, _)| std::cmp::Reverse(name.chars().count()));
    for r in runs {
        let id = string(&r["runId"]);
        let Some(tr) = traces.get(id).filter(|_| !claimed.contains(id)) else {
            continue;
        };
        let title = string(&r["title"]);
        let low = title.to_lowercase();
        let Some(owner) = title_owner(r, entries, |entry| {
            array(&entry["operations"]["workflows"])
                .iter()
                .any(|group| matches_workflow(&low, string(&group["name"])))
        }) else {
            continue;
        };
        let Some((name, i, j)) = groups
            .iter()
            .find(|(name, i, _)| *i == owner && matches_workflow(&low, name))
        else {
            continue;
        };
        let jobs = &mut entries[*i]["operations"]["workflows"][*j]["jobs"];
        if !jobs.is_array() {
            *jobs = json!([])
        }
        if let Some(list) = jobs.as_array_mut() {
            list.push(historical(
                id,
                if title.is_empty() { name } else { title },
                tr,
            ));
        }
        claimed.insert(id.into());
    }
    for (_, i, j) in &groups {
        if let Some(jobs) = entries[*i]["operations"]["workflows"][*j]["jobs"].as_array_mut() {
            jobs.sort_by(|a, b| job_time(b).cmp(job_time(a)))
        }
    }
    claimed
}

fn job_time(job: &Value) -> &str {
    string(first(&[&job["started"], &job["scheduled"]]))
}
