use super::*;
use serde_json::json;

#[tokio::test]
async fn sums_parallel_attempts_across_pages_and_only_counts_surviving_work() {
    let root = RunId::new("root");
    let child = RunId::new("child");
    let ranges = vec![
        whole_part(root.clone(), Cursor::new("v2:5")),
        whole_part(child.clone(), Cursor::new("v2:4")),
    ];
    let record = |n, t, e| json!({"cursor": format!("v2:{n}"), "recordedAt":t,"event":e});
    let start = |id, name| json!({"kind":"node_started","reference":{"execution":id,"node":name}});
    let finish = |id| json!({"kind":"node_completed","completion":{"reference":{"execution":id}}});
    let first = [
        record(1, Some(10), json!({"kind":"run_started"})),
        record(2, Some(10), start("1", "work")),
        record(3, Some(15), start("2", "work")),
        record(4, Some(20), finish("2")),
        record(5, Some(30), finish("1")),
        record(6, Some(31), start("3", "discarded")),
    ];
    let second = [
        record(1, Some(35), json!({"kind":"prior_execution"})),
        record(2, Some(35), start("1", "work")),
        record(
            3,
            Some(35),
            json!({"kind":"wait_deferred","reference":{"execution":"1"}}),
        ),
        record(4, Some(35), start("2", "pending")),
    ];
    let root_id = &root;
    let first = &first[..];
    let second = &second[..];
    let summary = summarize(&root, None, &ranges, |id, cursor| async move {
        let source = if &id == root_id { first } else { second };
        let offset = cursor_sequence(&cursor).unwrap() as usize;
        let end = (offset + 3).min(source.len());
        Ok::<_, HistoryError>(TimingPage {
            events: source[offset..end].to_vec(),
            next: Cursor::new(format!("v2:{end}")),
        })
    })
    .await
    .unwrap();
    assert_eq!(
        json!(summary),
        json!({"runId":"root","wallClockMs":25,"nodes":[
            {"node":"work","executionCount":3,"timedExecutionCount":3,"totalDurationMs":25,"longestDurationMs":20},
            {"node":"pending","executionCount":1,"timedExecutionCount":0,"totalDurationMs":null,"longestDurationMs":null}
        ]})
    );
}

#[test]
fn missing_legacy_timestamps_do_not_become_zero_durations() {
    let mut timings = Timings::default();
    for record in [
        json!({"event":{"kind":"run_started"}}),
        json!({"event":{"kind":"node_started","reference":{"execution":"1","node":"check"}}}),
        json!({"recordedAt":50,"event":{"kind":"execution_voided","reference":{"execution":1}}}),
    ] {
        timings.record(&RunId::new("legacy"), &record).unwrap();
    }
    let summary = timings.finish(&RunId::new("legacy"), None);
    assert!(summary.wall_clock_ms.is_none());
    assert_eq!(summary.nodes[0].execution_count, 1);
    assert!(summary.nodes[0].total_duration_ms.is_none());
}

#[test]
fn cross_run_totals_keep_the_longest_execution_and_skip_unmeasured_runs() {
    let mut aggregate = AggregateTimings::default();
    for (id, wall, sum, longest) in [
        ("a", Some(10), Some(14), Some(8)),
        ("b", None, Some(7), Some(5)),
        ("b", None, Some(7), Some(5)),
    ] {
        aggregate
            .add(RunTimingSummary {
                run_id: RunId::new(id),
                part_id: None,
                wall_clock_ms: wall,
                nodes: vec![NodeTiming {
                    node: "worker".to_owned(),
                    execution_count: 3,
                    timed_execution_count: 2,
                    total_duration_ms: sum,
                    longest_duration_ms: longest,
                }],
            })
            .unwrap();
    }
    let report =
        aggregate.finish(&openengine_cluster_protocol::RunProfileName::new("review").unwrap());
    assert_eq!(report["runCount"], 2);
    assert_eq!(report["timedRunCount"], 1);
    assert_eq!(report["totalRunWallClockMs"], 10);
    assert_eq!(
        report["nodes"],
        json!([{"node":"worker","runCount":2,"executionCount":6,"timedExecutionCount":4,"totalDurationMs":21,"longestDurationMs":8}])
    );
}
