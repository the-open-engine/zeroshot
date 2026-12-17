use super::*;

#[path = "promotion.rs"]
mod promotion;

pub(super) fn git(root: &Path, args: &[&str]) {
    let mut cmd = host::run_strings(&["git"]);
    cmd.extend(args.iter().map(|s| s.to_string()));
    let result = host::default_host().run(&cmd, Some(root), 10, None);
    assert!(result.ok(), "{}", result.text());
}

fn prepare(f: &Fixture) -> PathBuf {
    git(
        &f.cwd,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "base",
        ],
    );
    git(&f.cwd, &["branch", "-M", "main"]);
    git(
        &f.cwd,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/worktree-fixture.git",
        ],
    );
    let wt = f.home.join(".local/state/feature");
    fs::create_dir_all(wt.parent().unwrap()).unwrap();
    git(
        &f.cwd,
        &[
            "worktree",
            "add",
            "-b",
            "feature/worktree",
            wt.to_str().unwrap(),
        ],
    );
    git(&wt, &["branch", "--set-upstream-to", "main"]);
    git(
        &wt,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "feature",
        ],
    );
    fs::write(wt.join("new-file"), "dirty").unwrap();
    let gh = f.home.join("bin/gh");
    fs::write(
        &gh,
        "#!/bin/sh\necho poll >> \"$HOME/gh-calls\"\ncat \"$HOME/prs\"\n",
    )
    .unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
    write(
        &f.home.join("prs"),
        json!([{"number":24,"url":"https://github.com/example/worktree-fixture/pull/24",
        "title":"Worktree support", "headRefName":"feature/worktree", "headRefOid":"abc",
        "statusCheckRollup":[{"name":"test", "conclusion":"FAILURE", "detailsUrl":"https://github.com/example/worktree-fixture/actions/runs/1"}]}]),
    );
    wt
}

#[test]
fn linked_checkout_deduplicates_and_preserves_recorded_run_identity() {
    let f = Fixture::new();
    let wt = prepare(&f);
    start_run(&f, &wt);
    let complete = f.snapshot(&[wt.to_str().unwrap(), f.cwd.to_str().unwrap()]);
    assert_eq!(complete["factories"].as_array().unwrap().len(), 1);
    assert_eq!(complete["factories"][0]["repoRoot"], json!(f.cwd));
    assert_eq!(complete["expeditionTimeline"][0]["attachedTo"], "current");
    // Without a fetched origin branch each checkout has its own fallback HEAD.
    let settlement = &complete["factories"][0]["settlement"];
    assert_eq!(settlement["totalCommits"], 2);
    assert_eq!(
        settlement["head"],
        json!(zeroshot_world_core::repo::settlement::git_head(
            wt.to_str().unwrap(),
            "HEAD"
        ))
    );
    let primary = f.snapshot(&[f.cwd.to_str().unwrap()]);
    assert_eq!(primary["factories"][0]["settlement"]["totalCommits"], 1);
}

#[test]
fn native_town_identity_reaches_local_runs_and_transcripts() {
    let f = Fixture::new();
    let wt = prepare(&f);
    let run = start_run(&f, &wt);
    let project = zeroshot_world_core::agents::project_dir(wt.to_str().unwrap());
    write(
        &f.home
            .join(format!(".claude/projects/{project}/local.jsonl")),
        json!({"type":"user", "cwd":wt,
            "timestamp":host::fmt_iso_secs(time::OffsetDateTime::now_utc()),
            "message":{"content":"Update the selected worktree"}}),
    );
    let feed = f.root.join("native.json");
    write(
        &feed,
        json!({"version":1, "factories":[{"name":"hosted", "repoId":"forge:repository:1",
            "webUrl":"https://github.com/example/worktree-fixture"}]}),
    );
    let args = [
        wt.to_str().unwrap(),
        "--factory-feed",
        feed.to_str().unwrap(),
    ];
    // A second discovery also exercises the persisted run and transcript projections.
    for _ in 0..2 {
        let data = f.snapshot(&args);
        let town = &data["factories"][0];
        assert_eq!(data["factories"].as_array().unwrap().len(), 1);
        assert_eq!(town["repoId"], "forge:repository:1");
        for (field, id_field, id) in [
            ("expeditions", "run", run.as_str()),
            ("expeditionTimeline", "run", run.as_str()),
            ("externalAgentTimeline", "id", "claude:local"),
        ] {
            let activity = data[field].as_array().unwrap();
            assert_eq!(activity.len(), 1, "{field}: {data}");
            assert_eq!(activity[0][id_field], id, "{field}");
            assert_eq!(activity[0]["repoId"], town["repoId"], "{field}");
            assert_eq!(activity[0]["attachedTo"], town["factory"], "{field}");
            assert_eq!(activity[0]["checkoutRoot"], json!(wt), "{field}");
            assert_eq!(activity[0]["branch"], "feature/worktree", "{field}");
            assert_eq!(activity[0]["worktree"], true, "{field}");
        }
    }
}

#[test]
fn ssh_checkout_and_https_feed_publish_one_town_and_drill_into_selected_worktree() {
    let f = Fixture::new();
    let wt = prepare(&f);
    git(
        &f.cwd,
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:example/worktree-fixture.git",
        ],
    );
    fs::create_dir(wt.join("feature-only")).unwrap();
    fs::write(wt.join("feature-only/app.rs"), "fn feature() {}\n").unwrap();
    git(&wt, &["add", "feature-only"]);
    git(
        &wt,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "feature files",
        ],
    );
    let feed = f.root.join("hosted.json");
    write(
        &feed,
        json!({"version":1, "runs":[
        {"runId":"hosted-one", "attachedTo":"hosted", "title":"one", "state":"running", "status":{"phase":"running"}, "runDetails":{"nodes":[], "executions":[], "complete":false, "source":"hosted", "factoryId":"factory-one", "executionSha":"hosted-sha"}},
        {"runId":"hosted-two", "attachedTo":"hosted", "title":"two", "state":"running", "status":{"phase":"running"}, "runDetails":{"nodes":[], "executions":[], "complete":false, "source":"hosted", "factoryId":"factory-two"}}
        ], "factories":[{
            "name":"hosted", "webUrl":"https://github.com/example/worktree-fixture",
            "graphProfiles":[
                {"name":"one", "graphId":"graph-one", "factoryId":"factory-one", "nodes":[], "edges":[]},
                {"name":"two", "graphId":"graph-two", "factoryId":"factory-two", "nodes":[], "edges":[]}
            ], "runTimeline":[{"id":"hosted-one"}, {"id":"hosted-two"}]
        }]}),
    );
    let selected = wt.to_str().unwrap();
    let feed = feed.to_str().unwrap();
    for args in [
        [selected, "--factory-feed", feed],
        ["--factory-feed", feed, selected],
    ] {
        let exported = f.snapshot(&args);
        let server = f.server(&args);
        let status = server.until(|s| s.get("loading").is_none() && s.get("hydrating").is_none());
        schema::validate(&status);
        for data in [&exported, &status] {
            assert_eq!(data["factories"].as_array().unwrap().len(), 1, "{data}");
            let town = &data["factories"][0];
            assert_eq!(town["checkoutRoot"], json!(wt));
            assert_eq!(town["repoRoot"], json!(f.cwd));
            assert_eq!(town["settlement"]["totalCommits"], 3);
            assert_eq!(town["graphProfiles"][0]["factoryId"], "factory-one");
            assert_eq!(town["graphProfiles"][1]["factoryId"], "factory-two");
            assert_eq!(town["runTimeline"][0]["id"], "hosted-one");
            assert_eq!(town["runTimeline"][1]["id"], "hosted-two");
            assert_eq!(data["expeditions"].as_array().unwrap().len(), 2);
            assert_eq!(
                data["expeditions"][0]["runDetails"]["executionSha"],
                "hosted-sha"
            );
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let village = loop {
            let (code, village) = server.request("GET", "/api/village?repoId=github.com%2Fexample%2Fworktree-fixture&grouping=folders&paths=%5B%22feature-only%2Fapp.rs%22%5D", Value::Null);
            assert_eq!(code, 200, "{village}");
            if village["loading"] != true {
                break village;
            }
            assert!(Instant::now() < deadline, "village did not finish loading");
            std::thread::sleep(Duration::from_millis(25));
        };
        assert!(
            village.to_string().contains("feature-only/app.rs"),
            "{village}"
        );
    }
    assert!(
        !f.home.join("watch-calls").exists(),
        "feed runs must never request local transcripts"
    );
}

#[test]
fn unlisted_run_in_internal_worktree_promotes_its_parent_repository() {
    let mut f = Fixture::new();
    let wt = prepare(&f);
    let parent = f.cwd.clone();
    f.cwd = repo(&f.root, "unrelated");
    start_run(&f, &wt);
    let data = f.snapshot(&[]);
    assert!(contains(&data, &parent));
    assert!(!contains(&data, &wt));
    assert_eq!(data["expeditions"][0]["attachedTo"], "current");
    assert_eq!(data["expeditionTimeline"][0]["attachedTo"], "current");
    // Explicit targets never adopt a live run from outside them.
    let scoped = f.snapshot(&["."]);
    assert_eq!(scoped["factories"].as_array().unwrap().len(), 1);
    assert_eq!(scoped["expeditions"], json!([]));
    assert_eq!(scoped["expeditionTimeline"], json!([]));
}

fn start_run(f: &Fixture, wt: &Path) -> String {
    let now = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
    let id = format!("{now:012x}-0000-7000-8000-000000000001");
    write(
        &f.home.join("runs"),
        json!({"runs":[{"runId":id,"cwd":wt,
        "title":"Build feature","status":{"phase":"running"}}]}),
    );
    // Zeroshot adds the run's directory when it creates a run, which is what tells a server to list again.
    fs::create_dir_all(f.home.join(".local/state/zeroshot/runs").join(&id)).unwrap();
    id
}

fn bare_checkouts(f: &Fixture) -> (PathBuf, PathBuf, PathBuf) {
    fs::create_dir_all(f.cwd.join("src")).unwrap();
    fs::write(f.cwd.join("src/shared.rs"), "fn main() {}\n").unwrap();
    git(&f.cwd, &["add", "src/shared.rs"]);
    prepare(f);
    let bare = f.root.join("shared.git");
    git(&f.cwd, &["clone", "--bare", ".", bare.to_str().unwrap()]);
    git(
        &bare,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/example/worktree-fixture.git",
        ],
    );
    let main = f.root.join("main");
    let feature = f.root.join("feature");
    for (path, branch) in [(&main, "main"), (&feature, "feature/worktree")] {
        git(&bare, &["worktree", "add", path.to_str().unwrap(), branch]);
    }
    (bare, main, feature)
}

#[test]
fn bare_common_directory_unifies_registered_checkouts() {
    let mut f = Fixture::new();
    let (bare, main, feature) = bare_checkouts(&f);
    f.cwd = main.clone();
    for paths in [[&main, &feature], [&feature, &main]] {
        let data = f.snapshot(&paths.map(|p| p.to_str().unwrap()));
        assert_eq!(data["factories"].as_array().unwrap().len(), 1);
        let factory = &data["factories"][0];
        assert_eq!(factory["repoRoot"], json!(bare));
        assert_eq!(factory["checkoutRoot"], json!(paths[0]));
        assert_eq!(factory["worktree"], true);
    }
}
