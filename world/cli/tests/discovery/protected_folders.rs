use super::*;

fn git_ok(cwd: &Path, args: &[&str]) {
    let mut cmd = host::run_strings(&[
        "git",
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@e.test",
        "-c",
        "commit.gpgsign=false",
    ]);
    cmd.extend(host::run_strings(args));
    let result = host::default_host().run(&cmd, Some(cwd), 10, None);
    assert!(result.ok(), "git {args:?}: {}", result.text());
}

fn seed_protected_activity(f: &Fixture, docs: &Path, desk: &Path, dl: &Path) {
    let now = host::fmt_iso_secs(time::OffsetDateTime::now_utc());
    write(
        &f.home.join(".claude/projects/protected/one.jsonl"),
        json!({
            "type": "assistant",
            "cwd": desk,
            "timestamp": now,
            "message": {
                "content": [{
                    "type": "tool_use",
                    "input": {
                        "path": docs.join("notes.md"),
                        "file_path": dl.join("deck.pdf"),
                    }
                }]
            }
        }),
    );
    let run_ms = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
    write(
        &f.home.join("runs"),
        json!({
            "runs": [{
                "runId": format!("{:012x}-0000-7000-8000-000000000009", run_ms - 1000),
                "title": "Protected run",
                "cwd": docs,
                "status": {"phase": "running"}
            }]
        }),
    );
}

#[test]
fn passive_discovery_ignores_protected_user_folders_and_worktrees() {
    let mut f = Fixture::new();
    let visible = repo(&f.home.join("repos"), "visible");
    git_ok(&visible, &["commit", "-q", "--allow-empty", "-m", "init"]);
    let safe_wt = f.home.join("repos/wt-safe");
    let docs_wt = f.home.join("Documents/wt-hidden");
    fs::create_dir_all(docs_wt.parent().unwrap()).unwrap();
    for (branch, target) in [("safe", &safe_wt), ("hidden", &docs_wt)] {
        git_ok(
            &visible,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                target.to_str().unwrap(),
            ],
        );
    }
    let docs_repo = repo(&f.home.join("Documents"), "doc-repo");
    let desk_repo = repo(&f.home.join("Desktop"), "desk-repo");
    let dl_repo = repo(&f.home.join("Downloads"), "dl-repo");
    let lib_repo = repo(&f.home.join("Library/Application Support"), "app-repo");

    let targets = f.home.join(".config/zeroshot-world/targets");
    fs::create_dir_all(targets.parent().unwrap()).unwrap();
    fs::write(targets, visible.to_str().unwrap()).unwrap();
    seed_protected_activity(&f, &docs_repo, &desk_repo, &dl_repo);

    f.cwd = f.home.clone();
    let data = f.snapshot(&[]);
    assert!(contains(&data, &visible));
    for hidden in [&docs_repo, &desk_repo, &dl_repo, &lib_repo, &docs_wt] {
        assert!(
            !contains(&data, hidden),
            "should ignore {}",
            hidden.display()
        );
    }
}
