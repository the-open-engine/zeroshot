use super::*;
use serde_json::json;

fn sorted_jobs(jobs: Value) -> Vec<Job> {
    let mut entries = [serde_json::from_value(json!({
        "factory": "feed",
        "operations": {"workflows": [{"name": "nightly", "jobs": jobs}]}
    }))
    .unwrap()];
    backfill(&mut entries, &[], &Map::new());
    entries[0]
        .operations
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .workflows[0]
        .jobs
        .clone()
}

#[test]
fn jobs_use_nonempty_start_then_schedule_for_newest_first_order() {
    let jobs = sorted_jobs(json!([
        {"id": "older", "started": "2026-12-14T12:00:00Z", "scheduled": "2026-12-20T12:00:00Z"},
        {"id": "empty-start", "started": "", "scheduled": "2026-12-15T12:00:00Z"},
        {"id": "missing-start", "scheduled": "2026-12-16T12:00:00Z"},
        {"id": "newest", "started": "2026-12-17T12:00:00Z", "scheduled": "2026-12-10T12:00:00Z"}
    ]));
    let ids: Vec<_> = jobs.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(ids, ["newest", "missing-start", "empty-start", "older"]);
    assert_eq!(jobs[2].started.as_deref(), Some(""));
    assert_eq!(jobs[1].started, None);
}

#[test]
fn undated_jobs_keep_feed_order_for_empty_and_missing_timestamps() {
    let jobs = sorted_jobs(json!([
        {"id": "missing"},
        {"id": "empty-start", "started": ""},
        {"id": "empty-schedule", "scheduled": ""},
        {"id": "empty-both", "started": "", "scheduled": ""}
    ]));
    let ids: Vec<_> = jobs.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(
        ids,
        ["missing", "empty-start", "empty-schedule", "empty-both"]
    );
}
