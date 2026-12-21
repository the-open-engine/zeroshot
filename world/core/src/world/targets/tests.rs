use super::*;
use crate::host::{self, Host, default_host, run_strings};
use serde_json::json;
use std::{path::Path, sync::Arc};
use crate::world::{WorldConfig, snapshot_once, village_source_in};

#[test]
fn typed_workspace_keeps_shared_factories_and_exact_run_associations() {
    let dir = tempfile::tempdir().unwrap();
    let workspace: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/workspace-state.json")).unwrap();
    let path = dir.path().join("native.json");
    std::fs::write(
        &path,
        json!({"version":1, "workspaces":[workspace]}).to_string(),
    )
    .unwrap();
    let config = WorldConfig::new(dir.path()).factory_feeds(FactoryFeedSet::from_sources(vec![
        crate::feeds::FactoryFeedSource::File(path),
    ]));
    let data = snapshot_once(&config, Some(vec![]));
    let rows = data["factories"].as_array().unwrap();
    assert_eq!(rows.iter().filter(|r| r["kind"] == "factory").count(), 2);
    assert_eq!(rows.iter().filter(|r| r["kind"] == "repo").count(), 3);
    assert_eq!(data["expeditionTimeline"].as_array().unwrap().len(), 3);
    let runs = data["expeditionTimeline"].as_array().unwrap();
    let managed = runs.iter().find(|r| r["title"] == "Managed").unwrap();
    assert_eq!(managed["checkoutRoot"], "/synthetic/checkouts/second");
    assert_eq!(managed["revision"], "admitted-revision");
    let first = rows.iter().find(|r| r["displayName"] == "First").unwrap();
    let second = rows.iter().find(|r| r["displayName"] == "Second").unwrap();
    assert_eq!(managed["attachedTo"], second["factory"]);
    assert_ne!(managed["attachedTo"], first["factory"]);
    let shared = rows.iter().find(|r| r["displayName"] == "Shared").unwrap();
    assert_eq!(shared["targets"].as_array().unwrap().len(), 2);
    assert_eq!(shared["runTimeline"].as_array().unwrap().len(), 1);
    assert_eq!(shared["history"].as_array().unwrap().len(), 1);
    assert_eq!(data["externalAgentTimeline"].as_array().unwrap().len(), 2);
    assert_eq!(data["workspaces"][0]["runs"].as_array().unwrap().len(), 3);
}

#[test]
fn typed_workspace_replays_selected_checkout_and_bare_repository_without_activity() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main");
    std::fs::create_dir(&main).unwrap();
    let canonical = git_repo(&main);
    std::fs::create_dir(main.join("src")).unwrap();
    std::fs::write(main.join("src/main.rs"), "fn main() {}\n").unwrap();
    git(&main, &["add", "."]);
    git(&main, &["commit", "-qm", "Main"]);
    // Relative destinations also work with canonical Windows paths.
    git(&main, &["worktree", "add", "-b", "selected", "../selected"]);
    let selected = dir.path().join("selected");
    std::fs::create_dir(selected.join("selected_only")).unwrap();
    std::fs::write(
        selected.join("selected_only/lib.rs"),
        "pub fn selected() {}\n",
    )
    .unwrap();
    git(&selected, &["add", "."]);
    git(&selected, &["commit", "-qm", "Selected"]);
    git(dir.path(), &["clone", "--bare", "main", "bare.git"]);
    let bare = dir.path().join("bare.git").canonicalize().unwrap();
    let selected = selected.canonicalize().unwrap();
    let path = dir.path().join("native.json");
    std::fs::write(&path, json!({"version":1,"workspaces":[{
        "scope":{"id":"local","sources":["git"]},
        "repositories":[
            {"id":{"source":"git","id":"main"},"label":"Main", "repoRoot":canonical,"checkoutRoot":selected},
            {"id":{"source":"git","id":"bare"},"label":"Bare", "repoRoot":bare,"checkoutRoot":null}
        ]
    }]}).to_string()).unwrap();
    let config = WorldConfig::new(dir.path()).factory_feeds(FactoryFeedSet::from_sources(vec![
        crate::feeds::FactoryFeedSource::File(path),
    ]));
    for _ in 0..2 {
        let data = snapshot_once(&config, Some(vec![]));
        let rows = data["factories"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let main = rows.iter().find(|r| r["displayName"] == "Main").unwrap();
        let bare = rows.iter().find(|r| r["displayName"] == "Bare").unwrap();
        assert_eq!(main["checkoutRoot"], json!(selected));
        assert!(
            main["folders"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["name"] == "selected_only")
        );
        assert_ne!(main["settlement"]["head"], bare["settlement"]["head"]);
        assert_eq!(bare["checkoutRoot"], Value::Null);
        assert!(bare["settlement"]["totalCommits"].as_i64().unwrap() >= 2);
        assert!(data["expeditionTimeline"].as_array().unwrap().is_empty());
        assert!(data["externalAgentTimeline"].as_array().unwrap().is_empty());
    }
}

#[test]
fn legacy_routing_does_not_guess_from_labels_titles_or_path_substrings() {
    use crate::world::expedition_route::ExpeditionRoute;
    let configs = vec![crate::feeds::FactoryBinding {
        name: "same".into(),
        ..Default::default()
    }];
    let entries = vec![json!({"factory":"same", "repoId":"native:one"})];
    for run in [
        json!({"runId":"title", "title":"same needs review"}),
        json!({"runId":"path", "cwd":"/synthetic/same-unrelated"}),
        json!({"runId":"slug", "source":{"repository":"same"}}),
    ] {
        assert!(
            ExpeditionRoute::resolve(&run, &configs, &entries)
                .target(&entries)
                .is_none()
        );
    }
    let duplicate_labels = vec![
        entries[0].clone(),
        json!({"factory":"same", "repoId":"native:two"}),
    ];
    let run = json!({"runId":"explicit", "attachedTo":"same"});
    assert!(
        ExpeditionRoute::resolve(&run, &[], &duplicate_labels)
            .target(&duplicate_labels)
            .is_none()
    );
    let run = json!({"runId":"verified", "attachedTo":"same", "repoId":"native:two"});
    assert_eq!(
        ExpeditionRoute::resolve(&run, &[], &duplicate_labels)
            .target(&duplicate_labels)
            .unwrap()["repoId"],
        "native:two"
    );
}

fn git(root: &Path, args: &[&str]) {
    let mut command = run_strings(&[
        "git",
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
    ]);
    command.extend(args.iter().map(|s| s.to_string()));
    let result = default_host().run(&command, Some(root), 10, None);
    assert!(result.ok(), "{}", result.text());
}

fn feed(dir: &Path, factories: Value) -> FactoryFeedSet {
    let path = dir.join("factory-feed.json");
    std::fs::write(
        &path,
        json!({"version":1, "factories":factories}).to_string(),
    )
    .unwrap();
    FactoryFeedSet::from_sources(vec![crate::feeds::FactoryFeedSource::File(path)])
}

fn git_repo(dir: &std::path::Path) -> String {
    let run = |args: &[&str]| {
        assert!(
            default_host()
                .run(&run_strings(args), Some(dir), 10, None)
                .ok()
        )
    };
    run(&["git", "init", "-q", "-b", "main"]);
    run(&[
        "git",
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "init",
    ]);
    dir.canonicalize().unwrap().to_string_lossy().into_owned()
}

#[test]
fn native_town_identity_routes_checkout_activity_and_rejects_foreign_ids() {
    use crate::world::expedition_route::ExpeditionRoute;
    let dir = tempfile::tempdir().unwrap();
    let path = git_repo(dir.path());
    let checkout = dir.path().join("selected");
    git(
        dir.path(),
        &[
            "worktree",
            "add",
            "-b",
            "selected",
            checkout.to_str().unwrap(),
        ],
    );
    let checkout = checkout
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let feeds = feed(
        dir.path(),
        json!([{
            "name":"hosted", "repoId":"forge:repository:1", "repoRoot":path,
        }]),
    );
    let mut targets = Targets::load(std::slice::from_ref(&checkout), &feeds);
    let local = json!({"runId":"local", "cwd":checkout});
    let route = ExpeditionRoute::resolve(&local, &[], &targets.entries);
    assert_eq!(route.snapshot(&local)["repoId"], "forge:repository:1");
    assert!(route.target(&targets.entries).is_some());
    let agents = crate::agents::attach_agents(
        &[json!({"id":"claude:local", "cwd":checkout})],
        &mut targets.entries,
        &[],
        false,
        &mut |_, _| panic!("selected checkout must already be bound"),
    );
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0]["repoId"], "forge:repository:1");
    assert_eq!(agents[0]["checkoutRoot"], checkout);
    assert_eq!(agents[0]["branch"], "selected");

    let home = dir.path().join("home");
    let project = crate::agents::project_dir(&checkout);
    let transcript = home.join(format!(".claude/projects/{project}/local.jsonl"));
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    let now = time::OffsetDateTime::now_utc();
    std::fs::write(
        transcript,
        json!({"type":"user", "cwd":checkout,
        "timestamp":host::fmt_iso_secs(now - time::Duration::seconds(1)),
        "message":{"content":"Update the selected checkout"}})
        .to_string(),
    )
    .unwrap();
    let config_dir = home.join("config");
    let cache_dir = home.join("cache");
    let history = crate::agents::history_with(
        &targets.entries,
        &[],
        &[],
        crate::agents::HistoryOptions {
            home: &home,
            config_dir: &config_dir,
            cache_dir: &cache_dir,
            now: now.unix_timestamp() as f64,
            record_observations: false,
            match_folder: &repo::match_folder,
        },
    );
    assert_eq!(
        history.len(),
        1,
        "selected checkout transcripts must be discoverable"
    );
    assert_eq!(history[0]["repoId"], "forge:repository:1");
    assert_eq!(history[0]["checkoutRoot"], checkout);
    assert_eq!(history[0]["branch"], "selected");

    // Hosted runs carry their identity through projection; a familiar name cannot override it.
    for id in ["forge:repository:1", "forge:repository:other"] {
        let run = json!({"runId":"hosted", "repoId":id, "attachedTo":"hosted"});
        let route = ExpeditionRoute::resolve(&run, &[], &targets.entries);
        assert_eq!(route.snapshot(&run)["repoId"], id);
        assert_eq!(
            route.target(&targets.entries).is_some(),
            id == "forge:repository:1"
        );
        assert!(
            route.root.is_none(),
            "hosted identity must not infer a local checkout"
        );
    }
    // Even an explicit display-name binding to a different checkout cannot replace a Git ID.
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let other = git_repo(&other);
    let run = json!({"runId":"foreign-local", "attachedTo":"hosted", "cwd":other});
    let route = ExpeditionRoute::resolve(&run, &[], &targets.entries);
    assert_eq!(
        route.snapshot(&run)["repoId"],
        repo::git_tools::repository_id(&other).unwrap()
    );
    assert!(route.target(&targets.entries).is_none());
}

#[test]
fn ambiguous_repository_slugs_use_the_checkout_and_never_the_first_host() {
    use crate::world::expedition_route::{ExpeditionRoute, expeditions};
    use crate::world::metadata::SnapshotMetadata;

    let dir = tempfile::tempdir().unwrap();
    let path = git_repo(dir.path());
    git(
        dir.path(),
        &["remote", "add", "origin", "git@forge.example:org/api.git"],
    );
    for other_url in [
        "https://other.example/org/api.git",
        "https://forge.example:8443/org/api.git",
    ] {
        let selected = json!({"name":"selected-host", "repoId":"forge:selected",
            "webUrl":"https://forge.example/org/api.git"});
        let other = json!({"name":"other-host", "repoId":"forge:other", "webUrl":other_url});
        let mut observed = Vec::new();
        for checkout in [true, false] {
            for reverse in [false, true] {
                let factories = if reverse {
                    json!([selected, other])
                } else {
                    json!([other, selected])
                };
                let feeds = feed(dir.path(), factories);
                let paths = if checkout { vec![path.clone()] } else { vec![] };
                let mut targets = Targets::load(&paths, &feeds);
                assert_eq!(targets.entries.len(), 2);
                let mut run = json!({"runId":"live", "title":"Independent change",
                    "source":{"repository":"org/api"}, "status":{"phase":"running"}});
                if checkout {
                    run["cwd"] = json!(path);
                }
                let metadata = SnapshotMetadata::from_entries(&targets.configs, &targets.entries);
                let live = expeditions(
                    std::slice::from_ref(&run),
                    &metadata,
                    &mut targets.entries,
                    false,
                );
                observed.push(live.len());
                if checkout && let Some(activity) = live.first() {
                    assert_eq!(activity["attachedTo"], "selected-host");
                    assert_eq!(activity["repoId"], "forge:selected");
                    assert_eq!(activity["checkoutRoot"], path);
                }
                if !checkout {
                    // A unique slug still supports remote-only display without inferring a path.
                    let entry = targets
                        .entries
                        .iter()
                        .find(|e| e["factory"] == "selected-host")
                        .unwrap();
                    let entries = std::slice::from_ref(entry);
                    let route = ExpeditionRoute::resolve(&run, &[], entries);
                    assert_eq!(route.target(entries).unwrap()["factory"], "selected-host");
                    assert!(route.root.is_none());
                }
            }
        }
        assert_eq!(observed, [1, 1, 0, 0], "{other_url}");
    }
}

#[test]
fn configured_separate_clone_lanes_keep_the_native_town_identity() {
    use crate::world::expedition_route::{ExpeditionRoute, expeditions};
    use crate::world::metadata::SnapshotMetadata;

    let dir = tempfile::tempdir().unwrap();
    let primary = dir.path().join("primary");
    std::fs::create_dir(&primary).unwrap();
    let root = git_repo(&primary);
    git(
        &primary,
        &["remote", "add", "origin", "git@forge.example:org/api.git"],
    );
    for (n, (origin, matches)) in [
        (Some("https://forge.example:443/org/api.git"), true),
        (Some("ssh://git@forge.example:22/org/api"), true),
        (Some("https://other.example/org/api.git"), false),
        (Some("ssh://git@forge.example:2222/org/api.git"), false),
        (Some("https://forge.example:8443/org/api.git"), false),
        (Some("https://forge.example/fork/api.git"), false),
        (None, false),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("lane-{n}");
        git(dir.path(), &["clone", "-q", "primary", &name]);
        let checkout = dir.path().join(name);
        if let Some(origin) = origin {
            git(&checkout, &["remote", "set-url", "origin", origin]);
        } else {
            git(&checkout, &["remote", "remove", "origin"]);
        }
        git(&checkout, &["checkout", "-qb", "lane"]);
        let info = repo::git_tools::git_info(&checkout).unwrap();
        assert_ne!(info.canonical_root, root);
        let feeds = feed(
            dir.path(),
            json!([{
                "name":"hosted", "repoId":"forge:repository:1", "webUrl":"https://forge.example/org/api",
                "lanes":[{"lane":"main", "checkout":primary}, {"lane":"work", "checkout":checkout}]
            }]),
        );
        let mut targets = Targets::load(std::slice::from_ref(&root), &feeds);
        assert_eq!(targets.entries.len(), 1);
        let run = json!({"runId":"live", "title":"Independent change", "cwd":checkout,
            "status":{"phase":"running"}});
        let metadata = SnapshotMetadata::from_entries(&targets.configs, &targets.entries);
        let active = expeditions(
            std::slice::from_ref(&run),
            &metadata,
            &mut targets.entries,
            false,
        );
        assert_eq!(active.len(), usize::from(matches), "{origin:?}");
        if !matches {
            let route = ExpeditionRoute::resolve(&run, &targets.configs, &targets.entries);
            assert_eq!(route.snapshot(&run)["repoId"], info.repo_id);
            continue;
        }
        assert_eq!(active[0]["repoId"], "forge:repository:1");
        assert_eq!(active[0]["attachedTo"], "hosted");
        assert_eq!(active[0]["repoRoot"], info.canonical_root);
        assert_eq!(active[0]["checkoutRoot"], info.checkout_root);
        assert_eq!(active[0]["branch"], "lane");
        assert_eq!(targets.entries[0]["repoRoot"], root);
        let agents = crate::agents::attach_agents(
            &[json!({"id":"claude:lane", "cwd":checkout})],
            &mut targets.entries,
            &targets.configs,
            false,
            &mut |_, _| panic!("lane must already be bound"),
        );
        assert_eq!(agents[0]["repoId"], "forge:repository:1");
        assert_eq!(agents[0]["checkoutRoot"], info.checkout_root);

        let mut identified = run.clone();
        identified["repoId"] = json!("forge:other");
        assert!(
            ExpeditionRoute::resolve(&identified, &targets.configs, &targets.entries)
                .target(&targets.entries)
                .is_none()
        );
        for lanes in [
            json!([]),
            json!([{"lane":"work", "checkout":checkout, "workspace":true}]),
        ] {
            let mut entries = targets.entries.clone();
            entries[0]["lanes"] = lanes;
            let mut named = run.clone();
            named["attachedTo"] = json!("hosted");
            assert!(
                ExpeditionRoute::resolve(&named, &[], &entries)
                    .target(&entries)
                    .is_none(),
                "an alias or display name alone must not bind an independent clone"
            );
        }
    }
}

#[test]
fn repository_only_replay_uses_the_native_towns_remote_alias() {
    struct ReplayHost;
    impl Host for ReplayHost {
        fn now(&self) -> time::OffsetDateTime {
            time::OffsetDateTime::now_utc()
        }
        fn run(&self, _: &[String], _: Option<&Path>, _: u64, _: Option<&str>) -> host::CmdResult {
            panic!("repository replay must not launch a command")
        }
        fn stream_lines(&self, _: &[String], _: u64, _: bool) -> Vec<String> {
            vec![
                json!({"recordedAt":self.now().unix_timestamp() * 1000,
                "status":{"phase":"finished", "activeExecutions":[]}})
                .to_string(),
            ]
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = git_repo(dir.path());
    git(
        dir.path(),
        &["remote", "add", "origin", "git@forge.example:org/api.git"],
    );
    let checkout = dir.path().join("selected");
    git(
        dir.path(),
        &[
            "worktree",
            "add",
            "-b",
            "selected",
            checkout.to_str().unwrap(),
        ],
    );
    let checkout = checkout.canonicalize().unwrap();
    let feeds = feed(
        dir.path(),
        json!([{
            "name":"hosted", "repoId":"forge:repository:1", "webUrl":"https://forge.example/org/api.git"
        }]),
    );
    let mut targets = Targets::load(&[checkout.to_string_lossy().into_owned()], &feeds);
    assert_eq!(targets.entries.len(), 1);
    assert_eq!(targets.entries[0]["checkoutRoot"], json!(checkout));
    let run = json!({"runId":"completed", "title":"Independent change", "atCursor":"terminal",
        "source":{"repository":"org/api"}, "status":{"phase":"finished"}});
    for _ in 0..2 {
        let timeline = crate::traces::attach_with_scope(
            &mut targets.entries,
            &targets.configs,
            std::slice::from_ref(&run),
            crate::traces::RunContext {
                host: &ReplayHost,
                cache_dir: dir.path(),
                repo_root: &repo::repo_root,
            },
            false,
        );
        assert_eq!(
            timeline.len(),
            1,
            "completed repository-only runs must survive scoped replay"
        );
        assert_eq!(timeline[0]["repoRoot"], path);
        assert_eq!(timeline[0]["repoId"], "forge:repository:1");
        assert_eq!(timeline[0]["attachedTo"], "hosted");
        assert!(timeline[0]["ended"].is_string());
    }
}

#[test]
fn parallel_lookups_keep_configured_order_and_isolate_missing_repos() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("present");
    std::fs::create_dir_all(&repo_dir).unwrap();
    let repo = git_repo(&repo_dir);
    let missing = dir.path().join("missing-repo");
    let paths = [missing.to_string_lossy().into_owned(), repo.clone()];
    let targets = Targets::load(&paths, &FactoryFeedSet::none());
    assert_eq!(targets.entries.len(), 2);
    assert_eq!(targets.entries[0]["factory"], "missing-repo");
    assert!(targets.entries[0]["error"].is_string());
    let canonical = std::fs::canonicalize(&repo).unwrap();
    assert_eq!(targets.entries[1]["repoRoot"], json!(canonical));
    assert_eq!(targets.entries[1]["branch"], "main");
}

#[test]
fn explicit_json_factory_feed_loads_hosted_factories_alongside_repos() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("local-repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    let repo = git_repo(&repo_dir);
    let feed_path = dir.path().join("platform.json");
    std::fs::write(
        &feed_path,
        json!({
            "version": 1,
            "runs": [],
            "factories": [{
                "name": "platform-payments",
                "workSource": "schedule",
                "webUrl": "https://github.com/acme/payments",
                "graphProfiles": [{
                    "name": "PR Review",
                    "graphId": "g-1",
                    "factoryId": "fac-1",
                    "nodes": [
                        {"name": "worker", "kind": "agent", "stage": 0},
                        {"name": "review", "kind": "agent", "stage": 1}
                    ],
                    "edges": [
                        {"from": "worker", "to": "review"}
                    ]
                }]
            }]
        })
        .to_string(),
    )
    .unwrap();
    let feeds =
        FactoryFeedSet::from_sources(vec![crate::feeds::FactoryFeedSource::File(feed_path)]);
    let targets = Targets::load(&[repo], &feeds);
    assert_eq!(targets.entries.len(), 2);
    assert_eq!(targets.entries[0]["factory"], "platform-payments");
    assert_eq!(targets.entries[0]["kind"], "factory");
    assert_eq!(
        targets.entries[0]["webUrl"],
        "https://github.com/acme/payments"
    );
    assert_eq!(targets.entries[0]["graphProfiles"][0]["factoryId"], "fac-1");
    assert_eq!(targets.entries[1]["kind"], "repo");
}

#[test]
fn ssh_checkout_and_https_factory_share_history_and_keep_both_factory_ids() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let checkout = root.join("api");
    std::fs::create_dir(&checkout).unwrap();
    let path = git_repo(&checkout);
    git(
        &checkout,
        &[
            "remote",
            "add",
            "origin",
            "git@Forge.Example:Group/Subgroup/api.git",
        ],
    );
    std::fs::create_dir(checkout.join("src")).unwrap();
    std::fs::write(checkout.join("src/app.rs"), "fn main() {}\n").unwrap();
    git(&checkout, &["add", "."]);
    git(&checkout, &["commit", "-qm", "local history"]);

    for ids in [["one", "two"], ["two", "one"]] {
        let profiles: Vec<_> = ids
            .iter()
            .map(|id| {
                json!({
                    "name":id, "graphId":format!("graph-{id}"), "factoryId":format!("factory-{id}"),
                    "nodes":[{"name":"work", "kind":"agent", "stage":0}], "edges":[]
                })
            })
            .collect();
        let runs: Vec<_> = ids
            .iter()
            .map(|id| json!({"id":format!("run-{id}"), "executionSha":"hosted-revision"}))
            .collect();
        let feeds = feed(
            &root,
            json!([{"name":"Group/Subgroup/api", "webUrl":"https://forge.example/Group/Subgroup/api", "graphProfiles":profiles, "runTimeline":runs}]),
        );
        let source = format!("factory:{}", feeds.cache_keys()[0]);
        let mut scoped_runs = runs.clone();
        for run in &mut scoped_runs {
            run["id"] = json!(crate::feeds::public_run_id(
                &source,
                run["id"].as_str().unwrap()
            ));
        }
        let selected = path.clone();
        let config = WorldConfig::new(root.join("config"))
            .paths(Arc::new(move || vec![selected.clone()]))
            .factory_feeds(feeds);
        let data = snapshot_once(&config, Some(vec![]));
        assert!(data.get("loading").is_none() && data.get("hydrating").is_none());
        assert_eq!(data["factories"].as_array().unwrap().len(), 1, "{data}");
        let town = &data["factories"][0];
        assert_eq!(town["repoId"], "forge.example/Group/Subgroup/api");
        assert_eq!(town["repoRoot"], path);
        assert_eq!(town["checkoutRoot"], path);
        assert_eq!(town["settlement"]["totalCommits"], 2);
        assert!(
            !town["settlement"]["timeline"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(town["graphProfiles"], json!(profiles));
        let projected_runs = town["runTimeline"].as_array().unwrap();
        assert_eq!(projected_runs.len(), scoped_runs.len());
        for (actual, expected) in projected_runs.iter().zip(&scoped_runs) {
            assert_eq!(actual["id"], expected["id"]);
            assert_eq!(actual["executionSha"], expected["executionSha"]);
            assert_eq!(actual["origin"]["source"], source);
            assert_eq!(
                actual["runDetails"],
                json!({"nodes":[],"executions":[],"complete":false})
            );
        }
        let source = village_source_in(&data, town["repoId"].as_str(), None).unwrap();
        assert_eq!(source.checkout, path);

        let public = crate::world::WorldSnapshot::from_value(data)
            .unwrap()
            .into_public()
            .to_value();
        let public = public.to_string();
        for private in [
            path.as_str(),
            "factory-one",
            "factory-two",
            "run-one",
            "run-two",
            "hosted-revision",
            "local history",
        ] {
            assert!(
                !public.contains(private),
                "public snapshot leaked {private}"
            );
        }
    }
}

#[test]
fn remote_alias_matching_preserves_servers_ports_owners_and_missing_origins() {
    for (origin, web, matches) in [
        (
            Some("git@Forge.Example:Group/Subgroup/api.git"),
            "https://forge.example/Group/Subgroup/api",
            true,
        ),
        (
            Some("ssh://git@forge.example:22/Group/Subgroup/api"),
            "https://forge.example:443/Group/Subgroup/api.git/",
            true,
        ),
        (
            Some("git@forge.example:Group/Subgroup/api"),
            "https://other.example/Group/Subgroup/api",
            false,
        ),
        (
            Some("ssh://git@forge.example:2222/Group/Subgroup/api.git"),
            "https://forge.example/Group/Subgroup/api",
            false,
        ),
        (
            Some("git@forge.example:Group/Subgroup/api.git"),
            "https://forge.example:8443/Group/Subgroup/api",
            false,
        ),
        (
            Some("git@forge.example:Group/Subgroup/api.git"),
            "https://forge.example/Fork/Subgroup/api",
            false,
        ),
        (
            Some("git@forge.example:Group/Subgroup/api.git"),
            "https://forge.example/Group/Other/api",
            false,
        ),
        (None, "https://forge.example/Group/Subgroup/api", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = git_repo(dir.path());
        // An upstream remote without an origin is not an identity hint.
        git(
            dir.path(),
            &[
                "remote",
                "add",
                if origin.is_some() {
                    "origin"
                } else {
                    "upstream"
                },
                origin.unwrap_or("git@forge.example:Group/Subgroup/api.git"),
            ],
        );
        let feeds = feed(dir.path(), json!([{"name":"hosted", "webUrl":web}]));
        let targets = Targets::load(&[path], &feeds);
        assert_eq!(
            targets.entries.len(),
            if matches { 1 } else { 2 },
            "{origin:?} {web}"
        );
    }
}

#[test]
fn native_identity_is_retained_and_conflicting_aliases_never_select_a_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let path = git_repo(dir.path());
    git(
        dir.path(),
        &["remote", "add", "origin", "git@forge.example:org/api.git"],
    );
    let first = json!({"name":"first", "repoId":"forge:repository:1", "webUrl":"https://forge.example/org/api"});
    let second = json!({"name":"second", "repoId":"forge:repository:2", "webUrl":"https://forge.example/org/api"});
    let feeds = feed(dir.path(), json!([first]));
    let targets = Targets::load(std::slice::from_ref(&path), &feeds);
    assert_eq!(targets.entries.len(), 1);
    assert_eq!(targets.entries[0]["repoId"], "forge:repository:1");
    assert_eq!(targets.entries[0]["checkoutRoot"], path);
    for records in [json!([first, second]), json!([second, first])] {
        let feeds = feed(dir.path(), records);
        let targets = Targets::load(std::slice::from_ref(&path), &feeds);
        assert_eq!(targets.entries.len(), 3);
        assert!(targets.entries[0]["repoRoot"].is_null());
        assert!(targets.entries[1]["repoRoot"].is_null());
    }
}

#[test]
fn explicit_worktree_owns_history_and_drill_down_even_when_feed_names_primary() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let primary = root.join("primary");
    std::fs::create_dir(&primary).unwrap();
    let path = git_repo(&primary);
    git(
        &primary,
        &["remote", "add", "origin", "git@forge.example:org/api.git"],
    );
    let linked = root.join("linked");
    // Git for Windows cannot create a worktree through a canonical verbatim path.
    git(&primary, &["worktree", "add", "-b", "feature", "../linked"]);
    std::fs::create_dir(linked.join("feature-only")).unwrap();
    std::fs::write(linked.join("feature-only/app.rs"), "fn feature() {}\n").unwrap();
    git(&linked, &["add", "."]);
    git(&linked, &["commit", "-qm", "feature history"]);
    let head = repo::settlement::git_head(linked.to_str().unwrap(), "HEAD").unwrap();
    for supplied_root in [Value::Null, json!(primary), json!(linked)] {
        let mut record = json!({"name":"hosted", "webUrl":"https://forge.example/org/api"});
        if !supplied_root.is_null() {
            record["repoRoot"] = supplied_root;
            record["checkoutRoot"] = json!(primary);
        }
        let feeds = feed(&root, json!([record]));
        for selected in [
            [linked.clone(), primary.clone()],
            [primary.clone(), linked.clone()],
        ] {
            let feature_first = selected[0] == linked;
            let config = WorldConfig::new(root.join("config"))
                .paths(Arc::new(move || {
                    selected
                        .iter()
                        .map(|p| p.to_str().unwrap().to_owned())
                        .collect()
                }))
                .factory_feeds(feeds.clone());
            for _ in 0..2 {
                let data = snapshot_once(&config, Some(vec![]));
                assert_eq!(data["factories"].as_array().unwrap().len(), 1);
                let town = &data["factories"][0];
                assert_eq!(town["repoRoot"], path);
                assert_eq!(
                    town["checkoutRoot"],
                    json!(if feature_first { &linked } else { &primary })
                );
                assert_eq!(
                    town["settlement"]["totalCommits"],
                    if feature_first { 2 } else { 1 }
                );
                let source = village_source_in(&data, town["repoId"].as_str(), None).unwrap();
                assert_eq!(
                    source.checkout,
                    if feature_first {
                        linked.to_str().unwrap()
                    } else {
                        path.as_str()
                    }
                );
                if feature_first {
                    assert_eq!(town["settlement"]["head"], head);
                    assert_eq!(town["folders"][0]["name"], "feature-only");
                }
            }
        }
    }
}

#[test]
fn independent_selected_clones_make_remote_alias_ambiguous() {
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = ["first", "second"]
        .map(|name| {
            let root = dir.path().join(name);
            std::fs::create_dir(&root).unwrap();
            let path = git_repo(&root);
            git(
                &root,
                &["remote", "add", "origin", "git@forge.example:org/api.git"],
            );
            path
        })
        .into();
    let feeds = feed(
        dir.path(),
        json!([{"name":"hosted", "webUrl":"https://forge.example/org/api"}]),
    );
    for paths in [paths.clone(), paths.into_iter().rev().collect()] {
        let targets = Targets::load(&paths, &feeds);
        assert_eq!(targets.entries.len(), 3);
        assert!(targets.entries[0]["repoRoot"].is_null());
    }
}
