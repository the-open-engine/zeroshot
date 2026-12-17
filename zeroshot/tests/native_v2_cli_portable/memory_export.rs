use super::fixture::{Fixture, success};
use zeroshot_engine::native_v2_hosting::github_repository_keys;
use openengine_cluster_protocol::MemoryExportResponse;
use zeroshot_engine::native_v2_hosting::{
    ActiveMemoryStore, LessonDraft, LessonEvidence, LessonMutation, LessonScope,
};

fn draft(id: &str, scope: LessonScope) -> LessonDraft {
    LessonDraft {
        id: id.into(),
        scope,
        title: "Quote \" and slash \\".into(),
        recommendation: "Preserve é and exact JSON escaping".into(),
        evidence: LessonEvidence {
            run_id: "private-run".into(),
            node_id: "worker".into(),
            references: vec!["event:1".into()],
            costly_recurring_reason: "Repeated mistakes cost time".into(),
        },
    }
}
fn repo(key: &str) -> LessonScope {
    LessonScope::Repository {
        repository: key.into(),
        files: vec!["src.rs".into()],
        folders: vec![],
        identifiers: vec![],
        keyword_groups: vec![],
    }
}

#[test]
fn memory_export_cli_is_readonly_deterministic_and_filters_all_active_scopes() {
    let fixture = Fixture::new();
    let state = fixture.root.path("state");
    let empty = fixture
        .command(&["memory", "list", "--json"])
        .env("ZEROSHOT_EXECUTION_REF", "memory-export-fixture-execution")
        .env(
            "ZEROSHOT_STEERING_CAPABILITY",
            fixture.root.path("missing-steering-capability"),
        )
        .output()
        .unwrap();
    success(&empty);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&empty.stdout).unwrap(),
        serde_json::json!({"format_version":1,"lessons":[]})
    );
    assert!(!state.exists());
    let path = state.join("active-memory").join("lessons.sqlite3");
    let keys = github_repository_keys("owner/repo").unwrap();
    let mut store = ActiveMemoryStore::open(&path).unwrap();
    let graph = |repository: Option<String>, hash: char| LessonScope::Graph {
        graph_hash: hash.to_string().repeat(64),
        node_id: "review".into(),
        repository,
    };
    store
        .apply_batch(
            &[
                ("b", repo(&keys[0])),
                ("c", repo("repo:other")),
                ("a", graph(None, 'a')),
                ("d", graph(Some(keys[0].clone()), 'a')),
                ("e", graph(Some("repo:other".into()), 'b')),
            ]
            .map(|(id, scope)| LessonMutation::Upsert {
                expected_revision: None,
                draft: Box::new(draft(id, scope)),
            }),
        )
        .unwrap();
    store
        .apply_batch(&[
            LessonMutation::Upsert {
                expected_revision: Some(1),
                draft: Box::new(draft("b", repo(&keys[0]))),
            },
            LessonMutation::Delete {
                id: "c".into(),
                expected_revision: 1,
            },
        ])
        .unwrap();
    let list = fixture.command(&["memory", "list"]).output().unwrap();
    success(&list);
    let repeat = fixture
        .command(&["memory", "list", "--json"])
        .output()
        .unwrap();
    success(&repeat);
    assert_eq!(list.stdout, repeat.stdout);
    let result: MemoryExportResponse = serde_json::from_slice(&list.stdout).unwrap();
    result.validate(&Default::default()).unwrap();
    assert_eq!(
        result
            .lessons
            .iter()
            .map(|l| l.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b", "d", "e"]
    );
    assert_eq!(result.lessons[1].revision, 2);
    assert!(!String::from_utf8_lossy(&list.stdout).contains("private-run"));
    for (options, ids) in [
        (vec!["--repository", "owner/repo"], vec!["b", "d"]),
        (
            vec![
                "--repository-id",
                keys[0].as_str(),
                "--graph-hash",
                &"a".repeat(64),
            ],
            vec!["d"],
        ),
        (vec!["--scope", "graph"], vec!["a", "d", "e"]),
        (vec!["--scope", "repository"], vec!["b"]),
        (vec!["--repository", "absent/repo"], vec![]),
    ] {
        let mut args = vec!["memory", "list"];
        args.extend(options);
        let output = fixture.command(&args).output().unwrap();
        success(&output);
        let selected: MemoryExportResponse = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            selected
                .lessons
                .iter()
                .map(|l| l.id.as_str())
                .collect::<Vec<_>>(),
            ids
        );
    }
    for options in [
        vec!["--repository", "owner/repo", "--repository-id", "repo:one"],
        vec!["--repository", "https://github.com/a/b"],
        vec!["--graph-hash", "bad"],
        vec!["--scope", "repository", "--graph-hash", &"a".repeat(64)],
        vec!["--scope", "all"],
    ] {
        let mut args = vec!["memory", "list"];
        args.extend(options);
        let output = fixture.command(&args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    store
        .apply_batch(&[LessonMutation::Upsert {
            expected_revision: None,
            draft: Box::new(draft("f", repo(&keys[1]))),
        }])
        .unwrap();
    let ambiguous = fixture
        .command(&["memory", "list", "--repository", "owner/repo"])
        .output()
        .unwrap();
    assert!(!ambiguous.status.success());
    assert!(ambiguous.stdout.is_empty());
    assert!(String::from_utf8_lossy(&ambiguous.stderr).contains("--repository-id"));
}

#[test]
fn memory_export_cli_uses_real_standalone_target_with_separate_client_state() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let fixture = Fixture::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let origin = format!("http://{address}");
    let storage = fixture.root.path("target-storage");
    let path = storage.join("active-memory").join("lessons.sqlite3");
    let mut store = ActiveMemoryStore::open(&path).unwrap();
    let keys = github_repository_keys("owner/repo").unwrap();
    store
        .apply_batch(&[LessonMutation::Upsert {
            expected_revision: None,
            draft: Box::new(draft("target-lesson", repo(&keys[0]))),
        }])
        .unwrap();
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut server = Server(
        fixture
            .command(&[
                "target",
                "serve",
                "--listen",
                &address.to_string(),
                "--public-origin",
                &origin,
                "--storage",
                storage.to_str().unwrap(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    // Registration performs discovery immediately; await the real discovery response first.
    loop {
        assert!(
            server.0.try_wait().unwrap().is_none(),
            "target exited before discovery"
        );
        if let Ok(mut stream) = std::net::TcpStream::connect(address) {
            use std::io::{Read, Write};
            stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            stream.write_all(format!("GET /.well-known/zeroshot-native-v2 HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
            let mut bytes = String::new();
            if stream.read_to_string(&mut bytes).is_ok()
                && bytes.contains("openengine.memory-export/v1")
            {
                break;
            }
        }
        assert!(Instant::now() < deadline, "target discovery timed out");
        std::thread::sleep(Duration::from_millis(25));
    }
    let added = fixture
        .command(&["target", "add", "memory-test", "--url", &origin, "--direct"])
        .output()
        .unwrap();
    success(&added);
    let output = fixture
        .command(&[
            "memory",
            "list",
            "--json",
            "--target",
            "memory-test",
            "--repository",
            "owner/repo",
        ])
        .output()
        .unwrap();
    success(&output);
    let result: MemoryExportResponse = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result.lessons.len(), 1);
    assert_eq!(result.lessons[0].id, "target-lesson");
    assert_eq!(result.lessons[0].repository.as_deref(), Some("owner/repo"));
    assert!(!fixture.root.path("state/active-memory").exists());
}
