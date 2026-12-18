use super::*;

#[test]
fn session_refresh_unions_spans_without_inflating_recorded_work() {
    let start = 1767225600000_i64;
    let spans = |minutes: &[(i64, i64)]| {
        minutes
            .iter()
            .map(|(from, to)| (start + from * 60_000, start + to * 60_000))
            .collect::<Vec<_>>()
    };
    for reverse in [false, true] {
        let mut previous = fixture();
        previous.sessions[0].spans = Some(spans(&[(0, 1), (5, 6)]));
        let unrelated = previous.sessions[1].spans.clone();
        for (incoming, expected, minutes) in [
            (Some(vec![(0, 2)]), vec![(0, 2), (5, 6)], 3),
            (Some(vec![(1, 4), (3, 5)]), vec![(0, 6)], 6),
            (
                Some(vec![(8, 10), (1, 2), (0, 6), (8, 9)]),
                vec![(0, 6), (8, 10)],
                8,
            ),
            (None, vec![(0, 6), (8, 10)], 8),
            (Some(vec![]), vec![(0, 6), (8, 10)], 8),
        ] {
            let mut current = fixture();
            current.sessions[0].spans = incoming.map(|mut ranges| {
                if reverse {
                    ranges.reverse();
                }
                spans(&ranges)
            });
            current.retain_history(&previous);
            for _ in 0..2 {
                let session = current
                    .sessions
                    .iter()
                    .find(|s| s.id.id == "standalone")
                    .unwrap();
                assert_eq!(session.spans, Some(spans(&expected)));
                let data = snapshot(std::slice::from_ref(&current));
                let row = data["externalAgentTimeline"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| s["title"] == "Outside a run")
                    .unwrap();
                assert_eq!(row["spans"], json!(spans(&expected)));
                let worked: i64 = row["spans"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| s[1].as_i64().unwrap() - s[0].as_i64().unwrap())
                    .sum();
                assert_eq!(worked, minutes * 60_000);
                assert_eq!(
                    current
                        .sessions
                        .iter()
                        .find(|s| s.id.id == "session")
                        .unwrap()
                        .spans,
                    unrelated
                );
                let saved: WorkspaceState = serde_json::from_value(json!(current)).unwrap();
                current.retain_history(&saved);
            }
            previous = current;
        }
    }
}

#[test]
fn explicit_session_end_terminates_replay_without_a_stopped_observation() {
    for observations in [
        None,
        Some(vec![]),
        Some(vec![SessionObservation {
            at_ms: 1767225600000,
            state: Some("working".into()),
            ..Default::default()
        }]),
        Some(vec![SessionObservation {
            at_ms: 1767225720000,
            state: Some("working".into()),
            ..Default::default()
        }]),
    ] {
        let mut view = fixture();
        view.sessions[1].observations = observations;
        let data = snapshot(std::slice::from_ref(&view));
        let row = data["externalAgentTimeline"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["title"] == "Managed session")
            .unwrap();
        let observations = row["observations"].as_array().unwrap();
        assert_eq!(
            observations.last().unwrap(),
            &json!({"atMs":1767225660000_i64,"state":"stopped"})
        );
        assert!(
            observations
                .iter()
                .all(|o| o["atMs"].as_i64().unwrap() <= 1767225660000)
        );
        assert!(
            !data["externalAgents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["id"] == row["id"])
        );
        // The compatibility stop does not rewrite the native activity evidence.
        let saved: WorkspaceState = serde_json::from_value(data["workspaces"][0].clone()).unwrap();
        let session = saved
            .sessions
            .iter()
            .find(|s| s.id.id == "session")
            .unwrap();
        assert_eq!(session.observations, view.sessions[1].observations);
    }
}

#[test]
fn running_native_executions_light_only_their_resolved_run() {
    let mut view = fixture();
    view.runs[0].state = Some("running".into());
    view.executions[1].state = Some("running".into());
    view.executions[2].state = Some("running".into());
    let mut unrelated = view.executions[1].clone();
    unrelated.id = id("other", "left");
    unrelated.run = id("other", "same-run");
    unrelated.parent = None;
    view.executions.push(unrelated);
    for conflicted in [false, true] {
        let mut view = view.clone();
        if conflicted {
            let mut conflict = view.executions[2].clone();
            conflict.run = id("native", "adhoc");
            view.executions.push(conflict);
        }
        let data = snapshot(&[view]);
        let managed = data["expeditions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["title"] == "Managed")
            .unwrap();
        assert_eq!(managed["runDetails"]["phase"], "running");
        let active = managed["runDetails"]["active"].as_array().unwrap();
        assert_eq!(active.len(), if conflicted { 1 } else { 2 });
        assert!(active.iter().all(|a| a["node"] == "build"));
        assert_eq!(
            active
                .iter()
                .map(|a| a["executionId"].as_str().unwrap())
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            active.len()
        );
        assert_eq!(managed["runDetails"]["nodes"][0]["name"], "build");
        let adhoc = data["expeditions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["title"] == "Ad hoc")
            .unwrap();
        assert!(adhoc["runDetails"].is_null());
    }
}
