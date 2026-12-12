//! Exercise the shipped reader over retained ledgers; no controller or provider is started.
use super::*;
use openengine_cluster_protocol::{RunId, TokenCount, UnixTimestampMillis};
use serde_json::json;
use zeroshot_engine::native_v2_admission::NativeV2Admission;
use zeroshot_engine::native_v2_contract::{RunSubmission, TokenUsageDelta};
use zeroshot_engine::v2_run_ledger::{CreateRun, RunEvent, RunLedger, sqlite::SqliteRunLedger};

struct Retained {
    id: RunId,
    storage: PathBuf,
    submission: RunSubmission,
    ledger: SqliteRunLedger,
}

impl Retained {
    async fn new(fixture: &Fixture, ending: &str) -> Self {
        let id = RunId::new(uuid::Uuid::now_v7().to_string());
        // cmd.exe's mklink requires native separators when testing redirected storage.
        let storage = fixture.root.path("state").join("runs").join(id.as_str());
        std::fs::create_dir_all(&storage).unwrap();
        let read = |name| {
            serde_json::from_slice::<Value>(&std::fs::read(fixture.root.path(name)).unwrap())
                .unwrap()
        };
        let submission: RunSubmission = serde_json::from_value(json!({
            "title":"Retained history", "submissionKey":id, "graph":read("graph.json"),
            "runtime":read("runtime.json"), "initialInput":null
        }))
        .unwrap();
        let admitted = NativeV2Admission.admit(submission.clone()).await.unwrap();
        let ledger = SqliteRunLedger::open(storage.join("runs.sqlite3"))
            .unwrap()
            .with_wall_clock(std::sync::Arc::new(|| {
                UnixTimestampMillis::new(123_000).unwrap()
            }));
        ledger
            .create_or_get(CreateRun {
                run_id: id.clone(),
                submission_key: submission.submission_key.clone(),
                submission_digest: openengine_cluster_protocol::Sha256Digest::new("a".repeat(64))
                    .unwrap(),
                admitted,
            })
            .await
            .unwrap();
        let reference =
            json!({"runId":id,"node":"worker","execution":9007199254740993_u64,"nodeInstance":17});
        let start: RunEvent = serde_json::from_value(json!({
            "kind":"node_started", "reference":reference,
            "occurrence":{"node":"worker","mapIndices":[]},"attempt":1,"input":null
        }))
        .unwrap();
        let mut events = vec![RunEvent::RunStarted, start.clone()];
        // Force more than one bounded page, even though status has only one execution.
        events.extend((0..300).map(|n| {
            serde_json::from_value(json!({
                "kind":"safe_log", "execution":9007199254740993_u64,
                "timestamp":999_999,"stream":"output","line":format!("recorded {n}")
            }))
            .unwrap()
        }));
        for (index, outcome) in [
            json!({"status":"verified","output":{"answer":42},"artifacts":[]}),
            json!({"status":"verifier","output":null,"signals":{"decision":"accepted"},"diagnostic":{"reason":"checked"},"artifacts":[]}),
            json!({"status":"error","code":"refusal","reason":"policy_denied"}),
        ].into_iter().enumerate() {
            // Each completion is a distinct dispatch, with deliberately sparse execution IDs.
            let execution = 9007199254740993_u64 + index as u64;
            let mut next_start = serde_json::to_value(&start).unwrap();
            next_start["reference"]["execution"] = json!(execution);
            let mut completion_ref = reference.clone();
            completion_ref["execution"] = json!(execution);
            if index > 0 { events.push(serde_json::from_value(next_start).unwrap()); }
            events.push(
                serde_json::from_value(json!({"kind":"node_completed","completion":{
                    "reference":completion_ref,"outcome":outcome
                }}))
                .unwrap(),
            );
        }
        if ending != "running" {
            events.push(match ending {
            "finished" => serde_json::from_value(json!({"kind":"terminal","result":{"status":"succeeded","output":{"answer":42}}})).unwrap(),
            "suspended" => serde_json::from_value(json!({"kind":"suspended","suspension":{"reason":"command","node":"worker","createdAt":123_000}})).unwrap(),
            _ => unreachable!(),
        });
        }
        ledger.append(&id, events).await.unwrap();
        Self {
            id,
            storage,
            submission,
            ledger,
        }
    }

    fn link(&self, fixture: &Fixture, previous: Option<&Self>, next: Option<&Self>) {
        std::fs::write(
            self.storage.join("workspace-recovery.json"),
            serde_json::to_vec(&json!({
                "submission":self.submission,"workspace":fixture.workspace,
                "resumedFrom":previous.map(|p| &p.id),"successorRunId":next.map(|p| &p.id)
            }))
            .unwrap(),
        )
        .unwrap();
    }
}

fn history(fixture: &Fixture, id: &RunId, options: &[&str]) -> Value {
    let mut args = vec!["history", id.as_str()];
    args.extend_from_slice(options);
    fixture.json(&args)
}

fn failure(fixture: &Fixture, args: &[&str], code: &str) {
    let output = fixture
        .command(args)
        .env("ZEROSHOT_ERROR_FORMAT", "json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{args:?}");
    assert!(output.stdout.is_empty());
    let diagnostic: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(diagnostic["code"], code, "{diagnostic}");
}

#[tokio::test]
async fn list_warnings_do_not_publish_an_unreadable_private_record_identity() {
    let fixture = Fixture::new();
    let healthy = Retained::new(&fixture, "finished").await;
    let root = Retained::new(&fixture, "finished").await;
    let child = Retained::new(&fixture, "finished").await;
    root.link(&fixture, None, Some(&child));
    child.link(&fixture, Some(&root), None);
    drop(child.ledger);
    std::fs::write(child.storage.join("runs.sqlite3"), b"not a database").unwrap();

    let output = fixture.command(&["list"]).output().unwrap();
    success(&output);
    let listed: Value = serde_json::from_slice(&output.stdout).unwrap();
    let runs = listed["runs"].as_array().unwrap();
    assert!(runs.iter().any(|run| run["runId"] == healthy.id.as_str()));
    assert!(runs.iter().all(|run| run["runId"] != child.id.as_str()));
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    assert!(
        diagnostic.contains("unavailable local history"),
        "{diagnostic}"
    );
    assert!(!diagnostic.contains(child.id.as_str()), "{diagnostic}");
    assert!(
        !diagnostic.contains(&child.storage.display().to_string()),
        "{diagnostic}"
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains(child.id.as_str()));
}

#[tokio::test]
async fn history_paginates_typed_completions_and_exports_the_admitted_definition() {
    let fixture = Fixture::new();
    let run = Retained::new(&fixture, "finished").await;
    let before = tree(&run.storage);
    let first = history(&fixture, &run.id, &[]);
    assert_eq!(first["events"].as_array().unwrap().len(), 256);
    assert_eq!(first["complete"], false);
    let next = first["nextCursor"].as_str().unwrap();
    let second = history(&fixture, &run.id, &["--after", next]);
    assert_eq!(second["complete"], true);
    assert_eq!(second["finished"], true);
    assert_eq!(second["nextCursor"], second["headCursor"]);
    let events = second["events"].as_array().unwrap();
    let completions: Vec<_> = events
        .iter()
        .filter(|v| v["event"]["kind"] == "node_completed")
        .collect();
    assert_eq!(completions.len(), 3);
    assert_eq!(
        completions[0]["event"]["completion"]["outcome"]["output"],
        json!({"answer":42})
    );
    assert_eq!(
        completions[1]["event"]["completion"]["outcome"]["signals"]["decision"],
        "accepted"
    );
    assert_eq!(
        completions[1]["event"]["completion"]["outcome"]["diagnostic"],
        json!({"reason":"checked"})
    );
    assert_eq!(
        completions[2]["event"]["completion"]["outcome"]["code"],
        "refusal"
    );
    for event in first["events"].as_array().unwrap().iter().chain(events) {
        assert_eq!(event["recordedAt"], 123_000);
        if let Some(reference) = event["event"].get("reference") {
            assert!(reference["execution"].is_string());
            assert_eq!(reference["nodeInstance"], "17");
        }
    }
    let empty = history(
        &fixture,
        &run.id,
        &["--after", second["nextCursor"].as_str().unwrap()],
    );
    assert!(empty["events"].as_array().unwrap().is_empty());
    assert_eq!(empty["complete"], true);
    let definition = history(&fixture, &run.id, &["--definition"]);
    let admitted = run.ledger.get(&run.id).await.unwrap().unwrap().admitted;
    assert_eq!(
        definition["graph"],
        serde_json::to_value(&run.submission.graph).unwrap()
    );
    assert_eq!(
        definition["runtime"],
        serde_json::to_value(&admitted.runtime).unwrap()
    );
    assert_eq!(definition["initialInput"], Value::Null);
    assert_eq!(definition["terminal"]["output"], json!({"answer":42}));
    assert_eq!(definition["phase"], "finished");
    // Physical selectors are rejected even for the original record.
    failure(
        &fixture,
        &["history", run.id.as_str(), "--part", run.id.as_str()],
        "request.invalid",
    );
    assert_eq!(before, tree(&run.storage));
}

#[tokio::test]
async fn history_errors_preserve_cursor_gap_and_unavailable_distinctions() {
    let fixture = Fixture::new();
    let missing = RunId::new(uuid::Uuid::now_v7().to_string());
    failure(&fixture, &["history", "no-retained-run"], "run_not_found");
    for options in [vec![], vec!["--definition"]] {
        let mut args = vec!["history", missing.as_str()];
        args.extend(options);
        failure(&fixture, &args, "run_not_found");
    }
    assert!(!fixture.root.path("state").exists());
    let run = Retained::new(&fixture, "finished").await;
    let before = tree(&run.storage);
    let head = history(&fixture, &run.id, &[])["headCursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let padded_head = head.replacen("r5.", "r5.0", 1);
    for cursor in [
        "invalid",
        "v2:999999",
        "v2:01",
        "v2:02",
        "v2:00",
        "v2:+2",
        &padded_head,
        "part:foreign:v2:0",
    ] {
        for part in [Vec::<&str>::new()] {
            for cursor in [cursor.to_owned(), format!("{}@{cursor}", run.id.as_str())] {
                let mut args = vec!["history", run.id.as_str(), "--after", &cursor];
                args.extend_from_slice(&part);
                failure(&fixture, &args, "invalid_cursor");
            }
        }
    }
    for cursor in [position(&run.id, &run.id, 2), head.clone()] {
        let page = history(&fixture, &run.id, &["--after", &cursor]);
        if cursor == head {
            assert_eq!(page["complete"], true);
            assert!(page["events"].as_array().unwrap().is_empty());
            assert_eq!(page["nextCursor"], head);
        }
    }
    failure(
        &fixture,
        &[
            "history",
            run.id.as_str(),
            "--definition",
            "--after",
            "v2:0",
        ],
        "request.invalid",
    );
    assert_eq!(before, tree(&run.storage));
    let connection = rusqlite::Connection::open(run.storage.join("runs.sqlite3")).unwrap();
    connection
        .execute(
            "UPDATE v2_run_events SET recorded_at_ms=NULL WHERE sequence=1",
            [],
        )
        .unwrap();
    // Legacy event positions have no recording time; later snapshots and log times cannot supply it.
    let page = history(&fixture, &run.id, &[]);
    assert!(page["events"][0].get("recordedAt").is_none());
    connection
        .execute("DELETE FROM v2_run_events WHERE sequence=2", [])
        .unwrap();
    drop(connection);
    let before = tree(&run.storage);
    failure(&fixture, &["history", run.id.as_str()], "history_gap");
    assert_eq!(before, tree(&run.storage));
    drop(run.ledger);
    std::fs::write(run.storage.join("runs.sqlite3"), b"invalid database").unwrap();
    let before = tree(&run.storage);
    for options in [vec![], vec!["--definition"]] {
        let mut args = vec!["history", run.id.as_str()];
        args.extend(options);
        failure(&fixture, &args, "history_unavailable");
    }
    assert_eq!(before, tree(&run.storage));
}

#[cfg(unix)]
#[tokio::test]
async fn history_reports_unavailable_for_inaccessible_directories_and_ledgers() {
    use std::os::unix::fs::PermissionsExt;

    struct RestorePermissions(PathBuf, Permissions);
    impl Drop for RestorePermissions {
        fn drop(&mut self) {
            std::fs::set_permissions(&self.0, self.1.clone()).unwrap();
        }
    }

    let fixture = Fixture::new();
    let run = Retained::new(&fixture, "finished").await;
    drop(run.ledger);
    let options = [vec![], vec!["--definition"]];
    for options in &options {
        history(&fixture, &run.id, options);
    }
    let before = tree(&run.storage);
    for (path, mode) in [
        (run.storage.clone(), 0o000),
        (run.storage.clone(), 0o300),
        (run.storage.clone(), 0o111),
        (run.storage.join("runs.sqlite3"), 0o000),
    ] {
        let restore = RestorePermissions(
            path.clone(),
            std::fs::metadata(&path).unwrap().permissions(),
        );
        std::fs::set_permissions(&path, Permissions::from_mode(mode)).unwrap();
        if path == run.storage
            && !std::fs::read_dir(&path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
        {
            eprintln!("skipping: directory permissions are not enforced for this user");
            return;
        }
        for options in &options {
            let mut args = vec!["history", run.id.as_str()];
            args.extend_from_slice(options);
            failure(&fixture, &args, "history_unavailable");
        }
        drop(restore);
        assert_eq!(before, tree(&run.storage));
    }
}

#[tokio::test]
async fn history_follows_continuations_and_rewinds_without_private_aliases() {
    let fixture = Fixture::new();
    let first = Retained::new(&fixture, "suspended").await;
    let second = Retained::new(&fixture, "finished").await;
    first.link(&fixture, None, Some(&second));
    second.link(&fixture, Some(&first), None);
    let before = tree(&fixture.root.path("state"));
    let definition = history(&fixture, &first.id, &["--definition"]);
    assert_eq!(definition["runId"], first.id.as_str());
    assert!(definition.get("parts").is_none());
    let mut cursor = None;
    let mut definitions = std::collections::HashSet::new();
    let mut count = 0;
    for _ in 0..10 {
        let options = cursor
            .as_deref()
            .map(|c| vec!["--after", c])
            .unwrap_or_default();
        let page = history(&fixture, &first.id, &options);
        assert_eq!(page["runId"], first.id.as_str());
        assert!(page.get("partId").is_none());
        definitions.insert(page["definitionPosition"].as_str().unwrap().to_owned());
        count += page["events"].as_array().unwrap().len();
        if page["complete"] == true {
            break;
        }
        cursor = Some(page["nextCursor"].as_str().unwrap().to_owned());
    }
    assert_eq!(definitions.len(), 2);
    assert_eq!(count, 616);
    failure(&fixture, &["history", second.id.as_str()], "run_not_found");
    let foreign = Retained::new(&fixture, "finished").await;
    let foreign_cursor = history(&fixture, &foreign.id, &[])["nextCursor"]
        .as_str()
        .unwrap()
        .to_owned();
    failure(
        &fixture,
        &["history", first.id.as_str(), "--after", &foreign_cursor],
        "invalid_cursor",
    );
    for part in [&first, &second] {
        for (path, entry) in tree(&part.storage) {
            assert_eq!(before.get(&path), Some(&entry));
        }
    }
    let rewind = Retained::new(&fixture, "running").await;
    rewind.ledger.append(&rewind.id,vec![serde_json::from_value(json!({"kind":"vector","vector":{
        "id":"restart-cut","runId":rewind.id,"createdAt":123_000,
        "kind":"continuation","resumedFrom":second.id,"historyThrough":format!("{}@v2:1",first.id.as_str())
    }})).unwrap()]).await.unwrap();
    second.link(&fixture, Some(&first), Some(&rewind));
    rewind.link(&fixture, Some(&second), None);
    let before = tree(&fixture.root.path("state"));
    let page = history(&fixture, &first.id, &[]);
    assert_eq!(page["events"].as_array().unwrap().len(), 1);
    assert_eq!(page["nextCursor"], position(&first.id, &rewind.id, 0));
    failure(
        &fixture,
        &[
            "history",
            first.id.as_str(),
            "--after",
            &position(&first.id, &first.id, 2),
        ],
        "invalid_cursor",
    );
    assert_eq!(
        history(&fixture, &first.id, &["--definition"])["runId"],
        first.id.as_str()
    );
    assert_eq!(before, tree(&fixture.root.path("state")));
}

fn position(root: &RunId, owner: &RunId, sequence: u64) -> String {
    zeroshot_engine::native_v2_observability::run_position(
        root,
        owner,
        &openengine_cluster_protocol::Cursor::new(format!("v2:{sequence}")),
    )
    .as_str()
    .to_owned()
}

#[tokio::test]
async fn history_definitions_aggregate_usage_without_hiding_incomplete_predecessors() {
    let fixture = Fixture::new();
    let first = Retained::new(&fixture, "running").await;
    let second = Retained::new(&fixture, "running").await;
    for (run, input, complete) in [(&first, 100, false), (&second, 200, true)] {
        let mut events = vec![RunEvent::RunTokenUsageObserved {
            usage: Some(TokenUsageDelta {
                input_tokens: TokenCount::new(input).unwrap(),
                output_tokens: TokenCount::new(input / 10).unwrap(),
                cache_read_input_tokens: Some(TokenCount::new(input / 5).unwrap()),
                cache_creation_input_tokens: Some(TokenCount::new(input / 20).unwrap()),
            }),
        }];
        if !complete {
            events.push(RunEvent::RunTokenUsageObserved { usage: None });
        }
        events.push(
            serde_json::from_value(if complete {
                json!({"kind":"terminal","result":{"status":"succeeded","output":null}})
            } else {
                json!({"kind":"suspended","suspension":{"reason":"command","node":"worker","createdAt":123_000}})
            })
            .unwrap(),
        );
        run.ledger.append(&run.id, events).await.unwrap();
    }
    first.link(&fixture, None, Some(&second));
    second.link(&fixture, Some(&first), None);
    let before = tree(&fixture.root.path("state"));
    let expected = json!({
        "inputTokens":300,"outputTokens":30,"cacheReadInputTokens":60,
        "cacheCreationInputTokens":15,"complete":false
    });
    let status = fixture.json(&["status", first.id.as_str()]);
    assert_eq!(status["status"]["metadata"]["tokenUsage"], expected);
    let definition = history(&fixture, &first.id, &["--definition"]);
    assert_eq!(definition["runId"], first.id.as_str());
    assert_eq!(definition["metadata"]["tokenUsage"], expected);
    failure(&fixture, &["history", second.id.as_str()], "run_not_found");
    assert_eq!(before, tree(&fixture.root.path("state")));
}

#[tokio::test]
async fn history_named_targets_fail_closed_without_reading_local_runs() {
    let fixture = Fixture::new();
    let run = Retained::new(&fixture, "finished").await;
    fixture.json(&["target", "list", "--json"]);
    let registry = fixture.root.path("config/targets.json");
    let mut targets: Value = serde_json::from_slice(&std::fs::read(&registry).unwrap()).unwrap();
    for (name, direct) in [("direct", true), ("hosted", false)] {
        targets["targets"][name] = json!({"id":uuid::Uuid::now_v7().to_string(),
            "name":name,"origin":"http://127.0.0.1:9", "access": if direct {
                json!({"mode":"direct"})
            } else {json!({"mode":"hosted","deviceToken":uuid::Uuid::now_v7().to_string()})}});
    }
    std::fs::write(&registry, serde_json::to_vec(&targets).unwrap()).unwrap();
    fixture.json(&["target", "list", "--json"]);
    let before = tree(&fixture.root.path("state"));
    for name in ["direct", "hosted"] {
        for options in [vec![], vec!["--definition"]] {
            let mut args = vec!["history", run.id.as_str(), "--target", name];
            args.extend(options);
            let output = fixture.command(&args).output().unwrap();
            assert!(!output.status.success());
            assert!(output.stdout.is_empty());
            assert!(String::from_utf8(output.stderr).unwrap().contains("local"));
        }
    }
    assert_eq!(before, tree(&fixture.root.path("state")));
}

#[tokio::test]
async fn history_retains_suspended_and_unavailable_running_storage() {
    let fixture = Fixture::new();
    for ending in ["suspended", "running"] {
        let run = Retained::new(&fixture, ending).await;
        let before = tree(&run.storage);
        let definition = history(&fixture, &run.id, &["--definition"]);
        assert_eq!(definition["phase"], ending);
        let page = history(&fixture, &run.id, &[]);
        assert_eq!(page["finished"], ending == "suspended");
        assert_eq!(before, tree(&run.storage));
    }
}

#[tokio::test]
async fn history_refuses_redirected_run_directories_and_ledgers() {
    let fixture = Fixture::new();
    let run = Retained::new(&fixture, "finished").await;
    drop(run.ledger);
    let outside = fixture.root.path("outside-history");
    std::fs::rename(&run.storage, &outside).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &run.storage).unwrap();
    #[cfg(windows)]
    success(
        &std::process::Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(&run.storage)
            .arg(&outside)
            .output()
            .unwrap(),
    );
    let before = tree(&outside);
    for options in [
        vec![],
        vec!["--definition"],
        vec!["--part", run.id.as_str()],
    ] {
        let mut args = vec!["history", run.id.as_str()];
        args.extend(options);
        let output = fixture.command(&args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    assert_eq!(before, tree(&outside));
    #[cfg(unix)]
    {
        std::fs::remove_file(&run.storage).unwrap();
        std::fs::rename(&outside, &run.storage).unwrap();
        let ledger = run.storage.join("runs.sqlite3");
        let external = fixture.root.path("external.sqlite3");
        std::fs::rename(&ledger, &external).unwrap();
        std::os::unix::fs::symlink(&external, &ledger).unwrap();
        let before = tree(&external);
        for options in [vec![], vec!["--definition"]] {
            let mut args = vec!["history", run.id.as_str()];
            args.extend(options);
            let output = fixture.command(&args).output().unwrap();
            assert!(!output.status.success());
            assert!(output.stdout.is_empty());
        }
        assert_eq!(before, tree(&external));
    }
    #[cfg(windows)]
    std::fs::remove_dir(&run.storage).unwrap();
}
