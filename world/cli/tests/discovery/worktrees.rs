use super::*;

#[path = "promotion.rs"]
mod promotion;

fn git(root: &Path, args: &[&str]) {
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
