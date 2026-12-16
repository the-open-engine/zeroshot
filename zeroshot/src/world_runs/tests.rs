use super::*;
use serde_json::json;
use zeroshot_engine::{
    native_v2_admission::NativeV2Admission,
    v2_run_ledger::{CreateRun, RunEvent, RunLedger, sqlite::SqliteRunLedger},
};

// No executable exists at the configured controller path. A subprocess-based
// implementation cannot read this retained run, its definition, events or logs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn world_local_run_feed_reads_retained_runs_without_cli_children() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let state = root.join("state");
    let id = RunId::new(uuid::Uuid::now_v7().to_string());
    let storage = state.join("runs").join(id.as_str());
    std::fs::create_dir_all(&storage).unwrap();
    #[cfg(windows)]
    protect_fixture_state(&state);
    let submission = serde_json::from_value(json!({
        "title":"World retained run", "submissionKey":id,
        "initialInput":null,
        "graph":{"profile":"openengine.graph.full/v1", "initialInput":{"kind":"null"},
            "policy":{"policy":"policy.native-v2@1","default":"deny"},
            "root":{"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}},
        "runtime":{"harness":"codex","provider":"openai","size":"host","nodes":{}}
    }))
    .unwrap();
    let admitted = NativeV2Admission.admit(submission).await.unwrap();
    let ledger = SqliteRunLedger::open(storage.join("runs.sqlite3")).unwrap();
    ledger
        .create_or_get(CreateRun {
            run_id: id.clone(),
            submission_key: openengine_cluster_protocol::IdempotencyKey::new(id.as_str()).unwrap(),
            submission_digest: openengine_cluster_protocol::Sha256Digest::new("a".repeat(64))
                .unwrap(),
            admitted,
        })
        .await
        .unwrap();
    ledger
        .append(
            &id,
            vec![
                RunEvent::RunStarted,
                RunEvent::SafeLog {
                    execution: None,
                    timestamp: openengine_cluster_protocol::UnixTimestampMillis::new(
                        1_725_000_000_123,
                    )
                    .unwrap(),
                    stream: zeroshot_engine::v2_run_ledger::SafeLogStream::System,
                    line: zeroshot_engine::v2_run_ledger::SafeLogLine::new("World retained log")
                        .unwrap(),
                    diagnostic: None,
                },
                serde_json::from_value(
                    json!({"kind":"terminal","result":{"status":"succeeded","output":null}}),
                )
                .unwrap(),
            ],
        )
        .await
        .unwrap();
    let feed = LocalRunFeed {
        backend: LocalCliBackend::new(
            state,
            root.join("no-cli-executable"),
            root.clone(),
            "git".into(),
        )
        .with_ready_timeout(Duration::ZERO),
        runtime: tokio::runtime::Handle::current(),
        log_cache: Mutex::new(LogTailCache::default()),
    };
    tokio::task::spawn_blocking(move || {
        let listing = feed.list();
        assert_eq!(listing.outcome, DiscoveryOutcome::Ready);
        let runs = listing.runs.unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["runId"], id.as_str());
        let status = feed.status(id.as_str()).unwrap();
        assert_eq!(status["status"]["phase"], "finished");
        assert_eq!(
            feed.definition(id.as_str()).unwrap()["graph"]["root"]["name"],
            "done"
        );
        assert!(
            !feed.history(id.as_str(), None).unwrap()["events"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(!feed.watch(&runs[0]).is_empty());
        let logs = feed.logs(id.as_str());
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0]["record"]["message"], "World retained log");
        let config =
            zeroshot_world_cli::zeroshot_world_core::world::WorldConfig::new(root.join("config"))
                .unlisted(true)
                .run_feed(std::sync::Arc::new(feed));
        let (data, _) =
            zeroshot_world_cli::zeroshot_world_core::world::snapshot_typed(&config, None).unwrap();
        assert_eq!(
            data.run_discovery.unwrap().state,
            zeroshot_world_cli::zeroshot_world_core::world::schema::RunDiscoveryState::Ready
        );
    })
    .await
    .unwrap();
}

// Retained directories must have the same owner and inherited ACL as engine-created
// state. Default Windows temporary-directory ACLs also grant other principals.
#[cfg(windows)]
fn protect_fixture_state(state: &std::path::Path) {
    let output = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            r#"
            $ErrorActionPreference = 'Stop'
            $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
            $acl = New-Object System.Security.AccessControl.DirectorySecurity
            $acl.SetSecurityDescriptorSddlForm("O:${sid}D:P(A;OICI;FA;;;${sid})(A;OICI;FA;;;SY)")
            $directories = @(Get-Item -LiteralPath $env:WORLD_TEST_STATE_ROOT) +
                @(Get-ChildItem -LiteralPath $env:WORLD_TEST_STATE_ROOT -Directory -Recurse)
            foreach ($directory in $directories) {
                Set-Acl -LiteralPath $directory.FullName -AclObject $acl
            }
        "#,
        ])
        .env("WORLD_TEST_STATE_ROOT", state)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn world_local_run_feed_logs_resumes_from_saved_cursor_with_bounded_tail() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let state = root.join("state");
    let id = RunId::new(uuid::Uuid::now_v7().to_string());
    let storage = state.join("runs").join(id.as_str());
    std::fs::create_dir_all(&storage).unwrap();
    #[cfg(windows)]
    protect_fixture_state(&state);
    let submission = serde_json::from_value(json!({
        "title":"World bounded log tail", "submissionKey":id,
        "initialInput":null,
        "graph":{"profile":"openengine.graph.full/v1", "initialInput":{"kind":"null"},
            "policy":{"policy":"policy.native-v2@1","default":"deny"},
            "root":{"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}},
        "runtime":{"harness":"codex","provider":"openai","size":"host","nodes":{}}
    }))
    .unwrap();
    let admitted = NativeV2Admission.admit(submission).await.unwrap();
    let ledger = SqliteRunLedger::open(storage.join("runs.sqlite3")).unwrap();
    ledger
        .create_or_get(CreateRun {
            run_id: id.clone(),
            submission_key: openengine_cluster_protocol::IdempotencyKey::new(id.as_str()).unwrap(),
            submission_digest: openengine_cluster_protocol::Sha256Digest::new("b".repeat(64))
                .unwrap(),
            admitted,
        })
        .await
        .unwrap();
    let mut initial_events = vec![RunEvent::RunStarted];
    for idx in 1..=70u64 {
        initial_events.push(RunEvent::SafeLog {
            execution: None,
            timestamp: openengine_cluster_protocol::UnixTimestampMillis::new(
                1_725_000_000_000 + idx,
            )
            .unwrap(),
            stream: zeroshot_engine::v2_run_ledger::SafeLogStream::System,
            line: zeroshot_engine::v2_run_ledger::SafeLogLine::new(format!("retained log {idx}"))
                .unwrap(),
            diagnostic: None,
        });
    }
    ledger.append(&id, initial_events).await.unwrap();

    let feed = std::sync::Arc::new(LocalRunFeed {
        backend: LocalCliBackend::new(
            state,
            root.join("no-cli-executable"),
            root.clone(),
            "git".into(),
        )
        .with_ready_timeout(Duration::ZERO),
        runtime: tokio::runtime::Handle::current(),
        log_cache: Mutex::new(LogTailCache::default()),
    });

    let feed_first = std::sync::Arc::clone(&feed);
    let id_first = id.clone();
    let first_cursor = tokio::task::spawn_blocking(move || {
        let logs = feed_first.logs(id_first.as_str());
        assert_eq!(logs.len(), RECENT_LOG_LIMIT);
        assert_eq!(logs[0]["record"]["message"], "retained log 11");
        assert_eq!(logs[59]["record"]["message"], "retained log 70");
        feed_first
            .log_cache
            .lock()
            .unwrap()
            .cursor(id_first.as_str())
            .expect("saved cursor after initial read")
    })
    .await
    .unwrap();

    ledger
        .append(
            &id,
            vec![
                RunEvent::SafeLog {
                    execution: None,
                    timestamp: openengine_cluster_protocol::UnixTimestampMillis::new(
                        1_725_000_000_071,
                    )
                    .unwrap(),
                    stream: zeroshot_engine::v2_run_ledger::SafeLogStream::System,
                    line: zeroshot_engine::v2_run_ledger::SafeLogLine::new("retained log 71")
                        .unwrap(),
                    diagnostic: None,
                },
                serde_json::from_value(
                    json!({"kind":"terminal","result":{"status":"succeeded","output":null}}),
                )
                .unwrap(),
            ],
        )
        .await
        .unwrap();

    let feed_second = std::sync::Arc::clone(&feed);
    let id_second = id.clone();
    tokio::task::spawn_blocking(move || {
        let logs = feed_second.logs(id_second.as_str());
        assert_eq!(logs.len(), RECENT_LOG_LIMIT);
        assert_eq!(logs[0]["record"]["message"], "retained log 12");
        assert_eq!(logs[59]["record"]["message"], "retained log 71");
        let next_cursor = feed_second
            .log_cache
            .lock()
            .unwrap()
            .cursor(id_second.as_str())
            .expect("saved cursor after incremental read");
        assert_ne!(next_cursor, first_cursor);

        let idle_logs = feed_second.logs(id_second.as_str());
        assert_eq!(idle_logs.len(), RECENT_LOG_LIMIT);
        assert_eq!(idle_logs[59]["record"]["message"], "retained log 71");
    })
    .await
    .unwrap();
}

#[test]
fn world_agent_feed_flag_is_repeatable() {
    use zeroshot_engine::native_v2_cli::{parse_native_v2_args, NativeV2CliCommand};
    let args = [
        "world",
        "--agent-feed",
        "one.json",
        "--agent-feed",
        "adapter",
    ]
    .into_iter()
    .map(std::ffi::OsString::from)
    .collect::<Vec<_>>();
    match parse_native_v2_args(args).unwrap() {
        NativeV2CliCommand::World { agent_feeds, .. } => {
            assert_eq!(agent_feeds, ["one.json", "adapter"])
        }
        other => panic!("unexpected command {other:?}"),
    }
}
