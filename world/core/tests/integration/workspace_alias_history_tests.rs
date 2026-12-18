use super::*;
use std::{
    collections::BTreeSet,
    process::Command,
    time::{Duration, Instant},
};
use zeroshot_world_core::world::WorldStore;

fn admitted() -> WorkspaceState {
    let mut view = fixture();
    view.runs[0].graph = Some(id("other", "graph-alias"));
    view.runs[0].parent = Some(id("other", "parent-alias"));
    view.runs[0].repository = Some(id("other", "repository-alias"));
    view.executions[1].parent = Some(id("other", "execution-alias"));
    for (kind, alias, canonical) in [
        (EntityKind::Graph, "graph-alias", "graph-v1"),
        (EntityKind::Run, "parent-alias", "adhoc"),
        (EntityKind::Repository, "repository-alias", "repo-2"),
        (EntityKind::Execution, "execution-alias", "parent"),
    ] {
        view.aliases.push(VerifiedAlias {
            kind,
            alias: id("other", alias),
            canonical: id("native", canonical),
            extra: serde_json::from_value(json!({"futureAlias":{"retained":true}})).unwrap(),
        });
    }
    view
}

fn retargeted(previous: &WorkspaceState) -> WorkspaceState {
    let mut current = previous.clone();
    current.graphs[0].id = id("native", "graph-v2");
    current.graphs[0].version = "2".into();
    current.graphs[0].nodes[0].name = "replacement".into();
    for alias in &mut current.aliases {
        alias.canonical = match alias.kind {
            EntityKind::Graph => id("native", "graph-v2"),
            EntityKind::Run => id("other", "same-run"),
            EntityKind::Repository => id("native", "repo-1"),
            EntityKind::Execution => id("native", "right"),
            _ => unreachable!(),
        };
    }
    current
}

fn links(view: &WorkspaceState) -> BTreeSet<(String, String, String, String, String)> {
    view.links()
        .into_iter()
        .map(|l| {
            (
                l.kind.into(),
                l.from.source,
                l.from.id,
                l.to.source,
                l.to.id,
            )
        })
        .collect()
}

#[test]
fn omitted_aliases_preserve_admitted_links_and_extension_fields() {
    let previous = admitted();
    let mut current = previous.clone();
    current.aliases.clear();
    current.retain_history(&previous);
    assert_eq!(links(&current), links(&previous));
    assert_eq!(
        current
            .aliases
            .iter()
            .filter(|a| a.alias != a.canonical)
            .count(),
        previous.aliases.len()
    );
    for alias in &previous.aliases {
        assert!(current.aliases.contains(alias));
    }
    let serialized = serde_json::to_value(&current).unwrap();
    let mut roundtrip: WorkspaceState = serde_json::from_value(serialized.clone()).unwrap();
    roundtrip.retain_history(&current);
    assert_eq!(serde_json::to_value(roundtrip).unwrap(), serialized);
}

#[test]
fn retargeted_aliases_remain_unresolved_across_repeated_refreshes_in_either_order() {
    for reverse in [false, true] {
        let mut previous = admitted();
        let mut current = retargeted(&previous);
        if reverse {
            previous.aliases.reverse();
            current.aliases.reverse();
        }
        current.retain_history(&previous);
        for _ in 0..2 {
            assert_eq!(
                current
                    .aliases
                    .iter()
                    .filter(|a| a.alias != a.canonical)
                    .count(),
                2 * previous.aliases.len()
            );
            for alias in &previous.aliases {
                assert!(current.resolve(alias.kind.clone(), &alias.alias).is_none());
                assert!(current.aliases.contains(alias));
            }
            let resolved = current.links();
            assert!(!resolved.iter().any(|l| (l.from == id("native", "same-run")
                && matches!(l.kind, "runGraph" | "runParent" | "runRepository"))
                || (l.from.id == "left" && l.kind == "executionParent")));
            assert!(resolved.iter().any(|l| l.kind == "executionParent"
                && l.from.id == "right"
                && l.to.id == "parent"));
            assert!(
                resolved.iter().any(|l| l.kind == "runRepository"
                    && l.from.id == "adhoc"
                    && l.to.id == "repo-1")
            );
            for link in resolved {
                assert!(current.resolve(link.from_kind, &link.from).is_some());
                assert!(current.resolve(link.to_kind, &link.to).is_some());
            }
            let historical = current
                .runs
                .iter()
                .find(|r| r.id == previous.runs[0].id)
                .unwrap();
            assert_eq!(historical.graph, previous.runs[0].graph);
            assert_eq!(historical.parent, previous.runs[0].parent);
            assert_eq!(historical.repository, previous.runs[0].repository);
            assert_eq!(historical.checkout_root, previous.runs[0].checkout_root);
            assert_eq!(historical.revision, previous.runs[0].revision);
            assert!(current.graphs.contains(&previous.graphs[0]));
            let previous = current.clone();
            current.aliases.clear();
            current.retain_history(&previous);
        }
    }
}

fn isolated_live_test(name: &str, run: impl FnOnce(&std::path::Path)) {
    const ROOT: &str = "ZEROSHOT_WORLD_ALIAS_HISTORY_TEST_ROOT";
    let Ok(root) = std::env::var(ROOT) else {
        // Keep discovery and caches isolated without mutating the test process environment.
        let dir = tempfile::tempdir().unwrap();
        let module = module_path!().split_once("::").unwrap().1;
        let test = format!("{module}::{name}");
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test, "--nocapture"])
            .env(ROOT, dir.path())
            .env("HOME", dir.path())
            .env("USERPROFILE", dir.path())
            .env("XDG_CACHE_HOME", dir.path().join("cache"))
            .env("XDG_CONFIG_HOME", dir.path().join("config"))
            .env("ZEROSHOT_BIN", dir.path().join("missing"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
        return;
    };
    run(std::path::Path::new(&root));
}

fn wait_for(store: &WorldStore, predicate: impl Fn(&Value) -> bool) -> Value {
    let started = Instant::now();
    loop {
        let data = store.snapshot_data();
        if data["loading"] != true && data["hydrating"] != true && predicate(&data) {
            return data;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "snapshot never ready: {data}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn row(data: &Value, title: &str) -> Value {
    data["expeditionTimeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["title"] == title)
        .unwrap()
        .clone()
}

#[test]
fn live_refresh_preserves_omitted_aliases_and_rejects_retargeted_aliases() {
    isolated_live_test(
        "live_refresh_preserves_omitted_aliases_and_rejects_retargeted_aliases",
        |root| {
            let path = root.join("feed.json");
            let write = |view: &WorkspaceState| {
                std::fs::write(&path, json!({"version":1,"workspaces":[view]}).to_string())
                    .unwrap();
            };
            let previous = admitted();
            write(&previous);
            let store = WorldStore::new(WorldConfig::new(root).factory_feeds(
                FactoryFeedSet::from_sources(vec![FactoryFeedSource::File(path.clone())]),
            ));
            store.start();
            let wait = |title: &str| {
                let data = wait_for(&store, |d| {
                    d["expeditionTimeline"]
                        .as_array()
                        .is_some_and(|rows| rows.iter().any(|r| r["title"] == title))
                });
                row(&data, title)
            };
            let admitted_row = wait("Managed");
            assert_eq!(admitted_row["runDetails"]["nodes"][0]["name"], "build");
            let mut omitted = previous.clone();
            omitted.aliases.clear();
            omitted.runs[0].title = Some("Omitted aliases".into());
            write(&omitted);
            store.request_refresh();
            let omitted_row = wait("Omitted aliases");
            let mut changed = retargeted(&previous);
            changed.runs[0].title = Some("Retargeted aliases".into());
            write(&changed);
            store.request_refresh();
            let changed_row = wait("Retargeted aliases");
            store.stop();
            assert_eq!(omitted_row["run"], admitted_row["run"]);
            assert_eq!(omitted_row["runDetails"], admitted_row["runDetails"]);
            assert_eq!(omitted_row["attachedTo"], admitted_row["attachedTo"]);
            assert_eq!(changed_row["run"], admitted_row["run"]);
            assert!(changed_row["runDetails"].is_null());
            assert!(changed_row["attachedTo"].is_null());
            let final_state: WorkspaceState =
                serde_json::from_value(store.snapshot_data()["workspaces"][0].clone()).unwrap();
            assert_eq!(
                final_state
                    .aliases
                    .iter()
                    .filter(|a| a.alias != a.canonical)
                    .count(),
                8
            );
            assert!(final_state.graphs.contains(&previous.graphs[0]));
        },
    );
}

#[test]
fn aliases_introduced_after_admission_cannot_redirect_canonical_identities() {
    let mut previous = fixture();
    previous.runs[0].parent = Some(id("native", "adhoc"));
    for reverse in [false, true] {
        let mut current = previous.clone();
        current.graphs[0].id = id("native", "graph-v2");
        current.graphs[0].version = "2".into();
        current.graphs[0].nodes[0].name = "replacement".into();
        for (kind, alias, canonical) in [
            (
                EntityKind::Graph,
                id("native", "graph-v1"),
                id("native", "graph-v2"),
            ),
            (
                EntityKind::Repository,
                id("native", "repo-2"),
                id("native", "repo-1"),
            ),
            (
                EntityKind::Run,
                id("native", "adhoc"),
                id("other", "same-run"),
            ),
            (
                EntityKind::Execution,
                id("native", "parent"),
                id("native", "right"),
            ),
        ] {
            current.aliases.push(VerifiedAlias {
                kind,
                alias,
                canonical,
                ..Default::default()
            });
        }
        if reverse {
            current.aliases.reverse();
        }
        let introduced = current.aliases.clone();
        current.retain_history(&previous);
        for _ in 0..2 {
            for alias in &introduced {
                assert!(
                    current.resolve(alias.kind.clone(), &alias.alias).is_none(),
                    "{} was redirected",
                    alias.alias.id
                );
                assert!(current.aliases.contains(alias));
            }
            assert!(
                !current
                    .links()
                    .iter()
                    .any(|l| l.from == id("native", "same-run")
                        && matches!(l.kind, "runGraph" | "runRepository" | "runParent"))
            );
            assert!(!current.links().iter().any(|l| l.kind == "executionParent"));
            assert!(current.links().iter().any(|l| l.kind == "sessionRepository"
                && l.from.id == "standalone"
                && l.to.id == "repo-1"));
            assert!(
                current
                    .resolve(EntityKind::Run, &id("other", "same-run"))
                    .is_some()
            );
            assert!(current.graphs.contains(&previous.graphs[0]));
            let roundtrip: WorkspaceState = serde_json::from_value(json!(current)).unwrap();
            current.aliases.clear();
            current.retain_history(&roundtrip);
        }
    }
}

#[test]
fn live_refresh_rejects_aliases_first_introduced_after_admission() {
    isolated_live_test(
        "live_refresh_rejects_aliases_first_introduced_after_admission",
        |root| {
            let path = root.join("feed.json");
            let previous = fixture();
            let write = |view: &WorkspaceState| {
                std::fs::write(&path, json!({"version":1,"workspaces":[view]}).to_string()).unwrap()
            };
            write(&previous);
            let store = WorldStore::new(WorldConfig::new(root).factory_feeds(
                FactoryFeedSet::from_sources(vec![FactoryFeedSource::File(path.clone())]),
            ));
            store.start();
            let before = wait_for(&store, |d| d["workspaces"].is_array());
            let mut current = previous.clone();
            current.runs[0].title = Some("New aliases".into());
            current.graphs[0].id = id("native", "graph-v2");
            current.graphs[0].version = "2".into();
            current.graphs[0].nodes[0].name = "replacement".into();
            for (kind, alias, canonical) in [
                (EntityKind::Graph, "graph-v1", "graph-v2"),
                (EntityKind::Repository, "repo-2", "repo-1"),
            ] {
                current.aliases.push(VerifiedAlias {
                    kind,
                    alias: id("native", alias),
                    canonical: id("native", canonical),
                    ..Default::default()
                });
            }
            write(&current);
            store.request_refresh();
            let after = wait_for(&store, |d| {
                d["expeditionTimeline"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|r| r["title"] == "New aliases"))
            });
            store.stop();
            let before = row(&before, "Managed");
            let after = row(&after, "New aliases");
            assert_eq!(before["runDetails"]["nodes"][0]["name"], "build");
            assert_eq!(after["run"], before["run"]);
            assert!(after["runDetails"].is_null());
            assert!(after["attachedTo"].is_null());
            assert_eq!(after["checkoutRoot"], before["checkoutRoot"]);
            assert_eq!(after["revision"], before["revision"]);
        },
    );
}

#[test]
fn live_refresh_retains_admission_through_partial_and_complete_feed_errors() {
    isolated_live_test(
        "live_refresh_retains_admission_through_partial_and_complete_feed_errors",
        |root| {
            let path = root.join("feed.json");
            let other_path = root.join("other.json");
            let write = |path: &std::path::Path, view: &WorkspaceState| {
                std::fs::write(path, json!({"version":1,"workspaces":[view]}).to_string()).unwrap()
            };
            let previous = fixture();
            let mut independent = fixture();
            independent.scope.id = "independent".into();
            independent.runs[0].title = Some("Independent".into());
            write(&path, &previous);
            write(&other_path, &independent);
            let store = WorldStore::new(WorldConfig::new(root).factory_feeds(
                FactoryFeedSet::from_sources(vec![
                    FactoryFeedSource::File(path.clone()),
                    FactoryFeedSource::File(other_path.clone()),
                ]),
            ));
            store.start();
            let before = wait_for(&store, |d| {
                d["workspaces"].as_array().is_some_and(|v| v.len() == 2)
            });
            std::fs::write(&path, "temporary malformed feed").unwrap();
            independent.runs[0].title = Some("Independent update".into());
            write(&other_path, &independent);
            store.request_refresh();
            let partial = wait_for(&store, |d| {
                d["factories"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|f| f["error"].is_string()))
            });
            assert_eq!(partial["workspaces"].as_array().unwrap().len(), 1);
            assert_eq!(
                row(&partial, "Independent update")["run"],
                row(&before, "Independent")["run"]
            );
            std::fs::write(&other_path, "another malformed feed").unwrap();
            store.request_refresh();
            let failed = wait_for(&store, |d| {
                d["factories"]
                    .as_array()
                    .is_some_and(|v| v.iter().filter(|f| f["error"].is_string()).count() == 2)
            });
            assert!(failed.get("workspaces").is_none());
            assert!(failed["expeditionTimeline"].as_array().unwrap().is_empty());
            let mut recovered = retargeted(&admitted());
            recovered.runs[0].title = Some("Recovered".into());
            recovered.runs[0].graph = Some(id("native", "graph-v2"));
            recovered.runs[0].repository = Some(id("native", "repo-1"));
            recovered.runs[0].parent = Some(id("other", "same-run"));
            recovered.runs[0].checkout_root = Some(Some("/synthetic/replacement".into()));
            recovered.runs[0].revision = Some("replacement-revision".into());
            recovered.aliases.clear();
            write(&path, &recovered);
            write(&other_path, &independent);
            store.request_refresh();
            let after = wait_for(&store, |d| {
                d["expeditionTimeline"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|r| r["title"] == "Recovered"))
            });
            store.stop();
            let before_row = row(&before, "Managed");
            let after_row = row(&after, "Recovered");
            for field in [
                "run",
                "runDetails",
                "attachedTo",
                "checkoutRoot",
                "revision",
            ] {
                assert_eq!(after_row[field], before_row[field], "{field}");
            }
            let state: WorkspaceState = serde_json::from_value(
                after["workspaces"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|v| v["scope"]["id"] == previous.scope.id)
                    .unwrap()
                    .clone(),
            )
            .unwrap();
            let run = state
                .runs
                .iter()
                .find(|r| r.id == previous.runs[0].id)
                .unwrap();
            assert_eq!(run.parent, previous.runs[0].parent);
            assert!(state.graphs.contains(&previous.graphs[0]));
            assert_eq!(after["workspaces"].as_array().unwrap().len(), 2);
        },
    );
}
