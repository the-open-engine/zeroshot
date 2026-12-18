use super::*;

#[test]
fn eligible_repositories_expose_shared_profiles_without_claiming_runs() {
    let view = fixture();
    let data = snapshot(&[view]);
    let rows = data["factories"].as_array().unwrap();
    let shared = rows.iter().find(|r| r["displayName"] == "Shared").unwrap();
    for label in ["First", "Second"] {
        let repo = rows.iter().find(|r| r["displayName"] == label).unwrap();
        assert_eq!(repo["graphProfiles"], shared["graphProfiles"]);
        assert!(repo["runTimeline"].as_array().is_none_or(Vec::is_empty));
    }
    let bare = rows.iter().find(|r| r["displayName"] == "Bare").unwrap();
    assert!(bare["graphProfiles"].as_array().unwrap().is_empty());
    let managed = data["expeditionTimeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["title"] == "Managed")
        .unwrap();
    let second = rows.iter().find(|r| r["displayName"] == "Second").unwrap();
    assert_eq!(managed["attachedTo"], second["factory"]);
    assert_eq!(managed["runDetails"]["factoryId"], shared["factory"]);
}

#[test]
fn native_session_activity_reaches_live_and_replay_rows() {
    let mut raw = json!(fixture());
    raw["sessions"][0]["started"] = json!("2026-01-01T00:00:00Z");
    raw["sessions"][0]["state"] = json!("working");
    raw["sessions"][0]["live"] = json!(true);
    raw["sessions"][0]["spans"] = json!([[1767225600000_i64, 1767225660000_i64]]);
    raw["sessions"][0]["observations"] = json!([
        {"atMs":1767225600000_i64,"state":"working","file":"src/lib.rs","action":"Editing"}
    ]);
    raw["sessions"][1]["started"] = json!("2025-12-31T23:00:00Z");
    raw["sessions"][1]["ended"] = json!("2025-12-31T23:30:00Z");
    raw["sessions"][1]["live"] = json!(false);
    raw["sessions"][1]["spans"] = json!([[1767222000000_i64, 1767223800000_i64]]);
    let view: WorkspaceState = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(json!(view), raw);
    let data = snapshot(std::slice::from_ref(&view));
    let live = data["externalAgents"].as_array().unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0]["title"], "Outside a run");
    assert_eq!(live[0]["state"], "working");
    assert_eq!(live[0]["startedMs"], 1767225600000_i64);
    let history = data["externalAgentTimeline"].as_array().unwrap();
    let standalone = history
        .iter()
        .find(|s| s["title"] == "Outside a run")
        .unwrap();
    assert_eq!(&live[0], standalone);
    assert_eq!(standalone["spans"], raw["sessions"][0]["spans"]);
    assert_eq!(standalone["observations"][0]["file"], "src/lib.rs");
    let managed = history
        .iter()
        .find(|s| s["title"] == "Managed session")
        .unwrap();
    assert_eq!(managed["endedMs"], 1767223800000_i64);
    assert_eq!(managed["managed"], true);
    let first = data["factories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["displayName"] == "First")
        .unwrap();
    assert_eq!(standalone["attachedTo"], first["factory"]);
    assert!(
        data["workspaces"][0]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"]["id"] == "standalone")
            .unwrap()["run"]
            .is_null()
    );

    let mut later = json!(view);
    later["sessions"][0]["started"] = json!("2026-01-02T00:00:00Z");
    later["sessions"][0]["ended"] = json!("2026-01-01T00:02:00Z");
    later["sessions"][0]["live"] = json!(false);
    later["sessions"][0]["spans"] = json!([[1767225660000_i64, 1767225720000_i64]]);
    later["sessions"][0]["observations"] = json!([{"atMs":1767225720000_i64,"state":"stopped"}]);
    let mut later: WorkspaceState = serde_json::from_value(later).unwrap();
    later.retain_history(&view);
    let recovered = snapshot(&[later]);
    assert!(recovered["externalAgents"].as_array().unwrap().is_empty());
    let ended = recovered["externalAgentTimeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["title"] == "Outside a run")
        .unwrap();
    assert_eq!(ended["startedMs"], standalone["startedMs"]);
    assert_eq!(ended["endedMs"], 1767225720000_i64);
    assert_eq!(ended["attachedTo"], standalone["attachedTo"]);
    assert_eq!(
        ended["spans"],
        json!([[1767225600000_i64, 1767225720000_i64]])
    );
    assert_eq!(ended["observations"].as_array().unwrap().len(), 2);
}

#[test]
fn refresh_preserves_nested_identity_extensions_and_admitted_endpoints() {
    let previous = fixture();
    let mut raw = json!(previous);
    for field in ["runs", "executions", "sessions", "graphs"] {
        raw[field][0]["id"]["futureIdentity"] = json!({"retained":field});
    }
    raw["runs"][0]["repository"]["futureReference"] = json!(true);
    raw["executions"][1]["parent"]["futureReference"] = json!(true);
    raw["sessions"][0]["repository"]["futureReference"] = json!(true);
    let mut refreshed: WorkspaceState = serde_json::from_value(raw).unwrap();
    refreshed.retain_history(&previous);
    for _ in 0..2 {
        let round = json!(refreshed);
        for field in ["runs", "executions", "sessions", "graphs"] {
            let original = json!(previous)[field][0]["id"]["id"].clone();
            let record = round[field]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"]["id"] == original)
                .unwrap();
            assert_eq!(record["id"]["futureIdentity"], json!({"retained":field}));
        }
        assert!(
            refreshed
                .links()
                .iter()
                .any(|l| l.kind == "runRepository" && l.to.id == "repo-2")
        );
        let run = refreshed
            .runs
            .iter()
            .find(|r| r.id.id == "same-run" && r.id.source == "native")
            .unwrap();
        assert_eq!(
            run.repository.as_ref().unwrap().extra["futureReference"],
            true
        );
        assert_eq!(run.revision, previous.runs[0].revision);
        let execution = refreshed
            .executions
            .iter()
            .find(|e| e.id.id == "left")
            .unwrap();
        assert_eq!(
            execution.parent.as_ref().unwrap().extra["futureReference"],
            true
        );
        let session = refreshed
            .sessions
            .iter()
            .find(|s| s.id.id == "standalone")
            .unwrap();
        assert_eq!(
            session.repository.as_ref().unwrap().extra["futureReference"],
            true
        );
        let mut unchanged = fixture();
        unchanged.retain_history(&refreshed);
        refreshed = serde_json::from_value(json!(unchanged)).unwrap();
    }
}
