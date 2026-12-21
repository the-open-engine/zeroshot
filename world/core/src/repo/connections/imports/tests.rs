use super::{
    Imports,
    fixture::{Fixture, Held, Reply, graph, ready},
    load::{Loader, convert, linked_opcore},
};
use crate::host::{Host, default_host};
use opcore::api::DependencyKind;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, sync::Arc, time::Duration};

#[test]
fn immutable_graph_is_shared_cached_on_disk_and_versioned() {
    let mut f = Fixture::new();
    let service = f.service();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            let service = Arc::clone(&service);
            let f = &f;
            scope.spawn(move || {
                service.get(&f.root, &f.head);
            });
        }
    });
    let graph = ready(&service, &f.root, &f.head);
    assert_eq!(graph["commit"], f.head);
    assert_eq!(graph["files"], json!(["a.ts", "alone.ts", "b.ts"]));
    assert_eq!(graph["coverage"]["future"]["fraction"], 0.5);
    assert_eq!(ready(&service, &f.root, &f.head), graph);
    assert_eq!(f.calls(), [(f.root.clone(), f.head.clone())]);
    drop(service);
    let service = f.service();
    assert_eq!(ready(&service, &f.root, &f.head), graph);
    assert_eq!(f.runs(), 1, "restart must use disk cache");
    f.commit();
    assert_eq!(ready(&service, &f.root, &f.head)["commit"], f.head);
    assert_eq!(f.runs(), 2);
    drop(service);
    let service = f.service_with("fixture-2", Duration::from_secs(30));
    assert_eq!(ready(&service, &f.root, &f.head)["commit"], f.head);
    assert_eq!(f.runs(), 3, "opcore version is part of the disk key");
    let other = Fixture::new();
    ready(&service, &other.root, &f.head);
    assert_eq!(f.runs(), 4, "repository is part of the key");
}

#[test]
fn unavailable_results_wait_for_a_new_head() {
    let mut f = Fixture::new();
    for (reply, reason) in [
        (Reply::Fail("revision is unreadable".into()), "unreadable"),
        (Reply::Hang, "timed out"),
    ] {
        f.reply(reply);
        // The version is part of the disk key, so each case starts uncached in one repository.
        let service = f.service_with(reason, Duration::from_millis(50));
        let first = ready(&service, &f.root, &f.head);
        assert!(
            first["unavailable"].as_str().unwrap().contains(reason),
            "{first}"
        );
        let runs = f.runs();
        // A working graph source does not cause a retry for the unchanged head.
        f.reply(Reply::Graph(graph(&["a.ts"], &[])));
        for _ in 0..10 {
            assert_eq!(ready(&service, &f.root, &f.head), first);
        }
        assert_eq!(f.runs(), runs);
        f.commit();
        assert_eq!(ready(&service, &f.root, &f.head)["commit"], f.head);
    }
}

#[test]
fn conversion_preserves_kinds_and_coverage_and_rejects_truncated_or_unsupported_graphs() {
    let mut linked = graph(
        &["a.ts", "b.ts", "c.rs"],
        &[
            ("a.ts", "b.ts", DependencyKind::Runtime),
            ("a.ts", "c.rs", DependencyKind::TypeOnly),
            ("b.ts", "c.rs", DependencyKind::Structural),
        ],
    );
    linked.coverage = json!({"files":3,"future":{"kept":true}})
        .as_object()
        .unwrap()
        .clone();
    linked.partial = true;
    let ready = serde_json::to_value(convert(linked.clone(), "head")).unwrap();
    let kinds: Vec<_> = ready["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["kind"])
        .collect();
    assert_eq!(kinds, ["runtime", "typeOnly", "structural"]);
    assert_eq!(ready["coverage"], json!(linked.coverage));
    let unavailable = |graph| {
        serde_json::to_value(convert(graph, "head")).unwrap()["unavailable"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let mut truncated = linked.clone();
    truncated.edges_truncated = true;
    assert!(unavailable(truncated).contains("truncated"));
    let mut unsupported = graph(&[], &[]);
    unsupported
        .coverage
        .insert("unsupportedFiles".into(), json!(3));
    assert!(unavailable(unsupported).contains("unsupported"));
}

#[test]
fn an_old_inflight_head_cannot_publish_over_the_new_head() {
    let mut f = Fixture::new();
    let held = Held::new(&f);
    let service = f.service();
    service.get(&f.root, &f.head);
    held.wait();
    f.commit();
    assert_eq!(
        serde_json::from_slice::<Value>(&service.get(&f.root, &f.head)).unwrap(),
        json!({"loading":true})
    );
    drop(held);
    assert_eq!(ready(&service, &f.root, &f.head)["commit"], f.head);
    assert_eq!(f.runs(), 2);
}

/// Server shutdown must abandon a build in progress, not wait out its time bound. If it waited,
/// this deadlocks: the build is released only after the service is dropped.
#[test]
fn stopping_abandons_the_build_in_progress() {
    let f = Fixture::new();
    let held = Held::new(&f);
    let service = f.service_with("fixture-1", Duration::from_secs(3600));
    service.get(&f.root, &f.head);
    held.wait();
    drop(service);
    drop(held);
}

const LINKED_CHILD: &str = "ZW_IMPORTS_LINKED_CHILD";

/// The regression this guards: the dependency layout ran an external `opcore` (`OPCORE_BIN` or
/// PATH) and was unavailable without a compatible one. The linked library needs neither.
#[test]
fn linked_opcore_builds_a_graph_without_an_opcore_executable() {
    if std::env::var_os(LINKED_CHILD).is_some() {
        let f = Fixture::new();
        let service = Imports::new(Loader {
            source: linked_opcore(),
            version: "linked".into(),
            directory: f.dir.path().join("cache"),
            timeout: Duration::from_secs(30),
        });
        let graph = ready(&service, &f.root, &f.head);
        assert_eq!(
            graph["edges"],
            json!([{"source":"a.ts","target":"b.ts","kind":"runtime"}]),
            "{graph}"
        );
        return;
    }
    // The environment is process-wide, so the check reruns this test in a child whose PATH holds
    // only git and whose opcore cache is private.
    let sandbox = tempfile::tempdir().unwrap();
    let bin = sandbox.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git"))
        .find(|path| path.is_file())
        .expect("git on PATH");
    std::os::unix::fs::symlink(git, bin.join("git")).unwrap();
    let name = concat!(
        module_path!(),
        "::linked_opcore_builds_a_graph_without_an_opcore_executable"
    );
    let name = name.split_once("::").unwrap().1;
    let exe = std::env::current_exe().unwrap();
    let env = BTreeMap::from([
        (LINKED_CHILD.to_owned(), "1".to_owned()),
        ("PATH".to_owned(), bin.to_str().unwrap().to_owned()),
        (
            "HOME".to_owned(),
            sandbox.path().to_str().unwrap().to_owned(),
        ),
        (
            "XDG_CACHE_HOME".to_owned(),
            sandbox.path().join("cache").to_str().unwrap().to_owned(),
        ),
    ]);
    let command = [exe.to_str().unwrap(), "--exact", name, "--nocapture"].map(String::from);
    let result = default_host().run_env(&command, &env, 30);
    assert!(result.ok(), "{}", result.text());
    // A filter that matched nothing would also succeed.
    assert!(result.out.contains("1 passed"), "{}", result.text());
}
