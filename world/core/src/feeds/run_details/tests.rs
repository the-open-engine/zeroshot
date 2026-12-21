use super::*;
use crate::{feeds::RunTarget, host::CmdResult};
use parking_lot::Mutex;
use std::path::Path;

struct Fixture {
    data: Value,
    available: usize,
    page_size: usize,
    failed: bool,
    fail_pages: bool,
    seconds: i64,
    calls: Mutex<Vec<Vec<String>>>,
}

impl Fixture {
    fn new() -> Self {
        let data: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/zeroshot-run.json"))
                .unwrap();
        Self {
            available: data["repairCursor"].as_u64().unwrap() as usize,
            data,
            page_size: 256,
            failed: false,
            fail_pages: false,
            seconds: 1000,
            calls: Mutex::new(vec![]),
        }
    }

    fn report(&self) -> Value {
        let finished = self.available == items(&self.data["events"]).len();
        json!({"runId":self.data["runId"], "atCursor":format!("opaque-status-{}",self.available),
            "status":{"phase":if finished {"finished"} else {"running"},
                "activeExecutions":if finished {json!([])} else {json!([{"node":"worker"}])},
                "terminalResult":if finished {json!({"status":"succeeded"})} else {Value::Null},
                "metadata":{"deliveryReceipt":if finished {self.data["delivery"].clone()} else {Value::Null}}}})
    }
}

impl Host for Fixture {
    fn now(&self) -> time::OffsetDateTime {
        time::OffsetDateTime::from_unix_timestamp(self.seconds).unwrap()
    }

    fn run(&self, cmd: &[String], _: Option<&Path>, timeout: u64, _: Option<&str>) -> CmdResult {
        assert_eq!(timeout, 1);
        self.calls.lock().push(cmd.to_vec());
        assert_eq!(&cmd[..2], &["zeroshot", "history"]);
        let body = if cmd.iter().any(|a| a == "--definition") {
            self.data["definition"].clone()
        } else {
            let events = items(&self.data["events"]);
            let start = cmd
                .iter()
                .position(|a| a == "--after")
                .map(|i| {
                    events
                        .iter()
                        .position(|e| e["cursor"] == cmd[i + 1])
                        .expect("cursor must be passed unchanged")
                        + 1
                })
                .unwrap_or(0);
            let end = self.available.min(start + self.page_size);
            json!({"events":events[start..end], "nextCursor":events[end-1]["cursor"], "complete":end == self.available})
        };
        CmdResult {
            code: i32::from(
                self.failed || (self.fail_pages && !cmd.iter().any(|a| a == "--definition")),
            ),
            out: body.to_string(),
            err: String::new(),
        }
    }
}

#[test]
fn only_positive_issue_numbers_leave_the_run_input() {
    let mut host = Fixture::new();
    for input in [
        json!("189"),
        json!(189),
        json!("189 secret"),
        json!(0),
        Value::Null,
    ] {
        let accepted = input == "189" || input == 189;
        host.data["definition"]["initialInput"] = json!({"issueNumber":input,"task":"secret"});
        let details = read(&host.report(), None, &host, 1);
        assert_eq!(details["issueNumber"].as_str(), accepted.then_some("189"));
        assert!(!details.to_string().contains("secret"));
    }
}

#[test]
fn rejection_and_repair_use_admitted_nodes_and_retain_both_reviews() {
    let host = Fixture::new();
    let details = read(&host.report(), None, &host, 1);
    assert_eq!(
        details["graphId"],
        profiles::graph_id(&host.data["definition"]["graph"])
    );
    let nodes = items(&details["nodes"]);
    assert_eq!(
        nodes
            .iter()
            .map(|n| n["stage"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [0, 1, 1, 2]
    );
    assert_eq!(nodes[1]["kind"], "verifier");
    let executions = items(&details["executions"]);
    assert_eq!(executions.len(), 4);
    assert_eq!(executions[1]["outcome"]["signals"]["verdict"], "rejected");
    assert_eq!(
        executions[1]["outcome"]["feedback"],
        "Keep repository scans out of status requests."
    );
    assert_eq!(executions[2]["outcome"]["signals"]["verdict"], "accepted");
    assert_eq!(executions[3]["state"], "running");
    assert_ne!(executions[0]["instance"], executions[3]["instance"]);
    host.calls.lock().clear();
    assert_eq!(read(&host.report(), Some(&details), &host, 1), details);
    assert!(
        host.calls.lock().is_empty(),
        "unchanged cursors reuse history"
    );
}

#[test]
fn pages_resume_exact_cursors_and_live_completion_retains_delivery() {
    let mut host = Fixture::new();
    host.page_size = 6;
    let first = read(&host.report(), None, &host, 1);
    assert_eq!(first["complete"], false);
    let second = read(&host.report(), Some(&first), &host, 1);
    assert_eq!(second["complete"], true);
    assert_eq!(items(&second["executions"]).len(), 4);
    assert_eq!(host.calls.lock()[2][4], first["cursor"]);
    host.available = items(&host.data["events"]).len();
    let done = read(&host.report(), Some(&second), &host, 32);
    assert_eq!(done["phase"], "finished");
    assert_eq!(done["result"]["status"], "succeeded");
    assert_eq!(
        done["delivery"]["links"]["url"],
        host.data["delivery"]["links"]["url"]
    );
    assert_eq!(items(&done["executions"]).len(), 7);
    assert_eq!(
        done["executions"][1]["outcome"]["signals"]["verdict"],
        "rejected"
    );
    assert!(done["endedAt"].is_i64());
}

#[test]
fn failures_retain_evidence_back_off_and_recover_without_duplicate_results() {
    let mut host = Fixture::new();
    let before = read(&host.report(), None, &host, 1);
    host.available += 1;
    host.failed = true;
    let failed = read(&host.report(), Some(&before), &host, 1);
    assert_eq!(failed["unavailable"], true);
    assert_eq!(failed["executions"], before["executions"]);
    host.calls.lock().clear();
    assert_eq!(read(&host.report(), Some(&failed), &host, 1), failed);
    assert!(host.calls.lock().is_empty());
    host.failed = false;
    host.seconds += 16;
    let recovered = read(&host.report(), Some(&failed), &host, 32);
    assert_eq!(recovered["unavailable"], false);
    assert_eq!(items(&recovered["executions"]).len(), 4);
    assert_eq!(recovered["executions"][3]["state"], "completed");
}

#[test]
fn caught_up_partial_reload_publishes_completions_and_preserves_known_starts() {
    let mut host = Fixture::new();
    let reference = |node, execution| json!({"runId":"admission","node":node,"execution":execution,"nodeInstance":execution});
    let worker = reference("worker", 1);
    let reviewer = reference("architecture_review", 2);
    let parallel = reference("interaction_review", 3);
    host.data["events"] = json!([
        {"cursor":"start","recordedAt":10,"event":{"kind":"node_started","reference":worker,"attempt":1}},
        {"cursor":"review-start","recordedAt":11,"event":{"kind":"node_started","reference":reviewer,"attempt":1}},
        {"cursor":"review-end","recordedAt":12,"event":{"kind":"node_completed","completion":{"reference":reviewer,"outcome":{"status":"verifier","signals":{"verdict":"rejected"}}}}},
        {"cursor":"worker-end","recordedAt":20,"event":{"kind":"node_completed","completion":{"reference":worker,"outcome":{"status":"verified"}}}},
        {"cursor":"parallel-end","recordedAt":30,"event":{"kind":"node_completed","completion":{"reference":parallel,"outcome":{"status":"verified"}}}},
        {"cursor":"terminal","recordedAt":40,"event":{"kind":"terminal"}}
    ]);
    host.available = 3;
    let before = read(&host.report(), None, &host, 32);
    host.available = 6;
    host.failed = true;
    let failed = read(&host.report(), Some(&before), &host, 32);
    assert_eq!(failed["unavailable"], true);
    host.failed = false;
    host.seconds += 16;
    host.data["events"].as_array_mut().unwrap().remove(0);
    host.available = 5;
    let mut report = host.report();
    report["status"]["metadata"] = json!({});
    let mut recovered = read(&report, Some(&failed), &host, 32);
    for _ in 0..2 {
        assert!(recovered.get("pendingHistory").is_none(), "{recovered}");
        assert_ne!(recovered["reload"], true);
        assert_eq!(recovered["caughtUp"], true);
        assert_eq!(recovered["complete"], false);
        assert_eq!(recovered["unavailable"], false);
        assert_eq!(recovered["delivery"], failed["delivery"]);
        let rows = items(&recovered["executions"]);
        let worker = rows.iter().find(|r| r["node"] == "worker").unwrap();
        assert_eq!(worker["state"], "completed");
        assert_eq!(worker["startedAt"], 10);
        assert_eq!(worker["endedAt"], 20);
        let parallel = rows
            .iter()
            .find(|r| r["node"] == "interaction_review")
            .unwrap();
        assert!(parallel["startedAt"].is_null());
        assert_eq!(parallel["endedAt"], 30);
        assert_eq!(
            rows.iter()
                .find(|r| r["node"] == "architecture_review")
                .unwrap()["outcome"],
            before["executions"][1]["outcome"]
        );
        host.calls.lock().clear();
        recovered = read(&report, Some(&recovered), &host, 32);
        assert!(
            host.calls.lock().is_empty(),
            "an unchanged partial history is already caught up"
        );
    }
    host.data["definition"]["historyRevision"] = json!("replacement");
    let mut report = host.report();
    report["historyRevision"] = json!("replacement");
    let replacement = read(&report, Some(&recovered), &host, 32);
    assert!(
        items(&replacement["executions"])
            .iter()
            .find(|r| r["node"] == "worker")
            .unwrap()["startedAt"]
            .is_null(),
        "another revision must not borrow the old start"
    );
}

#[test]
fn repeated_page_failures_and_partial_reloads_keep_all_retained_verdicts() {
    let mut host = Fixture::new();
    let before = read(&host.report(), None, &host, 1);
    host.available += 1;
    host.fail_pages = true;
    let mut retained = before.clone();
    for _ in 0..3 {
        retained = read(&host.report(), Some(&retained), &host, 1);
        assert_eq!(retained["unavailable"], true);
        assert_eq!(retained["executions"], before["executions"]);
        host.seconds += 16;
    }
    host.fail_pages = false;
    host.page_size = 3;
    let partial = read(&host.report(), Some(&retained), &host, 1);
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["executions"], before["executions"]);
    assert!(partial["pendingHistory"].is_object());
    let recovered = read(&host.report(), Some(&partial), &host, 32);
    assert_eq!(recovered["complete"], true);
    assert_eq!(recovered["unavailable"], false);
    assert!(recovered.get("pendingHistory").is_none());
    assert_eq!(items(&recovered["executions"]).len(), 4);
    assert_eq!(recovered["executions"][3]["state"], "completed");
    assert_eq!(
        recovered["executions"][1]["outcome"],
        before["executions"][1]["outcome"]
    );
}

#[test]
fn named_targets_route_definition_and_history_without_local_fallback() {
    let host = Fixture::new();
    let target = RunTarget::Named("isolated".into());
    let details = read(&host.report(), None, &target.on(&host), 32);
    assert_eq!(details["complete"], true);
    assert_eq!(host.calls.lock().len(), 2);
    for cmd in host.calls.lock().iter() {
        assert_eq!(&cmd[cmd.len() - 2..], &["--target", "isolated"]);
    }
}

#[test]
fn history_keeps_large_identities_exact_and_bounds_feedback_and_execution_count() {
    let mut details = json!({"executions":[]});
    for i in 0..300_u64 {
        let reference = json!({"runId":"part", "node":"worker", "execution":9_007_199_254_740_993_u64+i, "nodeInstance":i});
        // One oversized diagnostic is enough to show the bound.
        let diagnostic = if i == 299 {
            "x".repeat(20000)
        } else {
            "x".into()
        };
        apply_event(
            &mut details,
            &json!({"event":{"kind":"node_started","reference":reference,"attempt":1}}),
        );
        apply_event(
            &mut details,
            &json!({"event":{"kind":"node_completed","completion":{
            "reference":reference,"outcome":{"status":"verifier","diagnostic":diagnostic}}}}),
        );
    }
    assert_eq!(items(&details["executions"]).len(), MAX_EXECUTIONS);
    assert_eq!(details["truncated"], true);
    let oldest = &details["executions"][0];
    assert!(oldest["id"].as_str().unwrap().contains("9007199254741037"));
    assert_eq!(oldest["outcome"]["feedbackTruncated"], false);
    let newest = &details["executions"][MAX_EXECUTIONS - 1];
    assert!(newest["id"].as_str().unwrap().contains("9007199254741292"));
    assert_eq!(newest["outcome"]["feedback"].as_str().unwrap().len(), 16000);
    assert_eq!(newest["outcome"]["feedbackTruncated"], true);
}

#[test]
fn admitted_graph_bounds_are_explicit_and_a_new_revision_reloads_evidence() {
    let mut host = Fixture::new();
    let first = read(&host.report(), None, &host, 1);
    let mut report = host.report();
    report["historyRevision"] = json!(2);
    host.data["definition"]["historyRevision"] = json!(2);
    host.data["definition"]["graph"]["root"] = json!({"kind":"seq", "children":
        (0..140).map(|i| json!({"kind":"step","name":format!("node_{i}")})).collect::<Vec<_>>()});
    host.calls.lock().clear();
    let next = read(&report, Some(&first), &host, 1);
    assert_eq!(items(&next["nodes"]).len(), MAX_NODES);
    assert_eq!(next["graphTruncated"], true);
    assert_eq!(host.calls.lock().len(), 2);
    host.calls.lock().clear();
    assert_eq!(read(&report, Some(&next), &host, 1), next);
    assert!(host.calls.lock().is_empty());
}

#[test]
fn completed_nodes_keep_bounded_output_and_public_artifact_references() {
    let mut host = Fixture::new();
    let first = items(&host.data["events"])
        .iter()
        .position(|e| e["event"]["kind"] == "node_completed")
        .unwrap();
    let completion = &mut host.data["events"][first]["event"]["completion"]["outcome"];
    completion["output"] = json!({"summary":"Added the cache", "files":2});
    completion["artifacts"] = json!([
        {"artifactId":"report","mediaType":"text/markdown","redaction":"public","sha256":"abc"},
        {"artifactId":"secret","mediaType":"text/plain","redaction":"restricted"},
        {"name":"log","kind":"log","path":"out/log.txt","url":"javascript:alert(1)"},
        {"name":"site","url":"https://example.com/build"},
    ]);
    let details = read(&host.report(), None, &host, 1);
    let outcome = &details["executions"][0]["outcome"];
    assert_eq!(
        serde_json::from_str::<Value>(outcome["output"].as_str().unwrap()).unwrap(),
        json!({"summary":"Added the cache","files":2})
    );
    assert_eq!(outcome["outputTruncated"], false);
    assert_eq!(
        outcome["artifacts"],
        json!([
            {"name":"report","kind":"text/markdown"},
            {"name":"log","kind":"log","path":"out/log.txt"},
            {"name":"site","url":"https://example.com/build"},
        ])
    );
    assert_eq!(outcome["artifactsTruncated"], false);
    assert!(!details.to_string().contains("secret"));
    // Fixture outcomes with null output and no artifacts add no fields.
    let verifier = &details["executions"][1]["outcome"];
    assert!(verifier.get("output").is_none() && verifier.get("artifacts").is_none());
}

#[test]
fn output_text_and_artifact_lists_share_feedback_bounds() {
    let many: Vec<_> = (0..40)
        .map(|i| json!({"artifactId":format!("a{i}")}))
        .collect();
    let row = outcome(&json!({"status":"verified","output":"y".repeat(20000),"artifacts":many}));
    assert_eq!(row["output"].as_str().unwrap().len(), 16000);
    assert_eq!(row["outputTruncated"], true);
    assert_eq!(items(&row["artifacts"]).len(), MAX_ARTIFACTS);
    assert_eq!(row["artifactsTruncated"], true);
    let failed =
        outcome(&json!({"status":"error","code":"worker_failed","reason":"declared_failure"}));
    assert_eq!(failed["feedback"], "declared_failure");
}

// Breaks if editing one prompt in a checkout's graph.json kicks every in-flight run out of
// its foundry, or if a structural change (a renamed station) still claims the old topology.
#[test]
fn prompt_edits_keep_the_admitted_topology_and_structural_edits_do_not() {
    let host = Fixture::new();
    let details = read(&host.report(), None, &host, 1);
    let declared = |graph: &Value| profiles::profile("change", graph).unwrap();
    let mut graph = host.data["definition"]["graph"].clone();
    graph["root"]["children"][0]["body"]["children"][0]["instructions"] = json!("edited prompt");
    let edited = declared(&graph);
    assert_ne!(details["graphId"], edited.graph_id.as_str());
    assert_eq!(
        details["topologyId"].as_str(),
        edited.topology_id.as_deref()
    );
    graph["root"]["children"][0]["body"]["children"][0]["name"] = json!("planner");
    assert_ne!(
        details["topologyId"].as_str(),
        declared(&graph).topology_id.as_deref()
    );
}

#[test]
fn repeated_events_and_missing_starts_preserve_only_observed_intervals() {
    let mut details = json!({"executions":[]});
    let reference = json!({"runId":"admission", "node":"worker", "execution":1, "nodeInstance":1});
    let started = json!({"recordedAt":1000, "event":{"kind":"node_started","reference":reference,"attempt":1}});
    apply_event(&mut details, &started);
    apply_event(&mut details, &started);
    assert_eq!(
        items(&details["executions"]).len(),
        1,
        "overlapping history pages must deduplicate"
    );
    let missing = json!({"runId":"admission", "node":"parallel", "execution":2, "nodeInstance":2});
    apply_event(
        &mut details,
        &json!({"recordedAt":2000,"event":{"kind":"node_completed","completion":{"reference":missing,"outcome":{"status":"verified"}}}}),
    );
    assert_eq!(
        items(&details["executions"]).len(),
        2,
        "completion evidence survives a missing start"
    );
    assert!(details["executions"][1]["startedAt"].is_null());
    assert_eq!(details["executions"][1]["endedAt"], 2000);
    assert!(
        details["executions"][0]["endedAt"].is_null(),
        "another execution's end cannot close the missing interval"
    );
}

#[test]
fn terminal_result_does_not_prove_history_coverage_or_erase_delivery() {
    let mut host = Fixture::new();
    host.available = items(&host.data["events"]).len();
    let delivered = read(&host.report(), None, &host, 32);
    let mut failed = host.report();
    failed["status"]["terminalResult"] = json!({"status":"failed","reason":"after_delivery"});
    failed["status"]["metadata"] = json!({});
    let next = read(&failed, Some(&delivered), &host, 32);
    assert_eq!(next["result"]["status"], "failed");
    assert_eq!(next["delivery"], delivered["delivery"]);
    host.data["events"]
        .as_array_mut()
        .unwrap()
        .retain(|envelope| {
            envelope["event"]["kind"] != "node_completed"
                || envelope["event"]["completion"]["reference"]["execution"] != 7
        });
    host.available = items(&host.data["events"]).len();
    let missing_end = read(&failed, None, &host, 32);
    assert_eq!(missing_end["complete"], false);
    assert!(items(&missing_end["executions"]).last().unwrap()["endedAt"].is_null());
    host.data["definition"]["phase"] = json!("finished");
    host.data["definition"]["history"] =
        json!({"complete":false,"limitations":["missing_interval"]});
    let partial = read(&failed, None, &host, 32);
    assert_eq!(
        partial["complete"], false,
        "catching up to the head cannot repair a retained-history gap"
    );
    assert_eq!(partial["result"]["status"], "failed");
}
