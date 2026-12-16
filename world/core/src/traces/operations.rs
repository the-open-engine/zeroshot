use super::factory::state;
use super::records::{cut, string};
use crate::world::schema::{self, Factory, Job, Run};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};

#[cfg(test)]
mod tests;

pub(super) fn matches_workflow(title: &str, name: &str) -> bool {
    let w = name.to_lowercase();
    title == w
        || title
            .strip_prefix(&w)
            .is_some_and(|s| s.starts_with([' ', '/', ':']))
        || title.contains(&format!(" {w} job "))
}

fn enrich(run: &mut Run, trace: &Value) {
    run.started = Some(schema::field(&trace["started"]));
    run.ended = Some(schema::field(&trace["ended"]));
    run.outcome = schema::field(&trace["outcome"]);
    run.steps = schema::field(&trace["steps"]);
}

pub(super) fn backfill(
    entries: &mut [Factory],
    runs: &[Value],
    traces: &Map<String, Value>,
) -> BTreeSet<String> {
    let mut claimed = BTreeSet::new();
    let mut groups = HashMap::new();
    for (i, entry) in entries.iter_mut().enumerate() {
        for (j, group) in entry
            .operations
            .iter_mut()
            .flatten()
            .flat_map(|o| &mut o.workflows)
            .enumerate()
        {
            groups.insert(group.name.clone(), (i, j));
            for run in group
                .jobs
                .iter_mut()
                .flat_map(|j| j.runs.iter_mut().flatten())
            {
                claimed.insert(run.id.clone());
                if let Some(trace) = traces.get(&run.id) {
                    enrich(run, trace);
                }
            }
        }
    }
    let mut names: Vec<_> = groups.keys().collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.chars().count()));
    for row in runs {
        let id = string(&row["runId"]);
        let Some(trace) = traces.get(id).filter(|_| !claimed.contains(id)) else {
            continue;
        };
        let title = string(&row["title"]);
        let Some(name) = names
            .iter()
            .copied()
            .find(|n| matches_workflow(&title.to_lowercase(), n))
        else {
            continue;
        };
        let (i, j) = groups[name];
        if let Some(ops) = entries[i].operations.as_mut().and_then(Option::as_mut) {
            let mut run = Run {
                id: id.into(),
                title: Some(if title.is_empty() {
                    name.clone()
                } else {
                    title.into()
                }),
                state: schema::field(&state(trace)),
                ..Default::default()
            };
            enrich(&mut run, trace);
            let mut job = Job {
                id: format!("run-{}", cut(id, 8)),
                state: run.state.clone(),
                scheduled: schema::field(&trace["started"]),
                started: schema::field(&trace["started"]),
                finished: Some(schema::field(&trace["ended"])),
                runs: Some(vec![run]),
                ..Default::default()
            };
            job.extra.insert("historical".into(), Value::Bool(true));
            ops.workflows[j].jobs.push(job);
        }
        claimed.insert(id.into());
    }
    for entry in entries {
        for group in entry
            .operations
            .iter_mut()
            .flatten()
            .flat_map(|o| &mut o.workflows)
        {
            group.jobs.sort_by(|a, b| job_time(b).cmp(job_time(a)));
        }
    }
    claimed
}

fn job_time(job: &Job) -> &str {
    job.started
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(job.scheduled.as_deref())
        .unwrap_or_default()
}
