use super::*;

fn claude_files(
    home: &Path,
    entries: &[Value],
    configs: &[FactoryBinding],
    cutoff: f64,
    all: bool,
) -> Vec<PathBuf> {
    let registry = crate::agents::harnesses::registry(&home.join(".config/zeroshot-world"));
    message_files(
        (home, registry.get("claude").unwrap()),
        entries,
        configs,
        cutoff,
        all,
    )
    .into_iter()
    .map(|p| p.path)
    .collect()
}

fn transcript(home: &Path, cwd: &Path, id: &str) {
    let dir = home
        .join(".claude/projects")
        .join(parsing::project_dir(cwd.to_str().unwrap()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.jsonl")), "{}").unwrap();
}

#[test]
fn a_repository_kept_in_the_home_folder_does_not_bring_in_every_project() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap().join("home");
    let grouped = home.join("repos/app");
    let loose = home.join("notes");
    transcript(&home, &grouped, "in-the-repository");
    transcript(
        &home,
        &home.join("repos/.worktrees/app-fix"),
        "in-its-worktree",
    );
    transcript(&home, &loose, "in-the-loose-repository");
    transcript(
        &home,
        &home.join("Library/Application Support/robot"),
        "unrelated",
    );
    let entries = [json!({"repoRoot": grouped}), json!({"repoRoot": loose})];
    let mut found: Vec<_> = claude_files(&home, &entries, &[], 0.0, false)
        .iter()
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            "in-its-worktree",
            "in-the-loose-repository",
            "in-the-repository"
        ]
    );
}

#[test]
fn nested_locations_keep_scope_cutoff_and_share_places_by_project() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let app = home.join("repos/app");
    let mut descriptor = crate::agents::harnesses::registry(&home.join("config"))
        .get("claude")
        .unwrap()
        .clone();
    descriptor.transcript.root = "logs".into();
    descriptor.transcript.pattern = "archive/{cwd}/logs/**/{session}.events".into();
    let write = |cwd: &Path, id: &str, bucket: &str| {
        let path = descriptor.transcript.session_path(
            home,
            id,
            &parsing::project_dir(cwd.to_str().unwrap()),
        );
        let path = PathBuf::from(path.to_str().unwrap().replace("**", bucket));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{}").unwrap();
        path
    };
    let quiet = write(&home.join("repos/quiet"), "quiet", "one");
    let own = write(&app, "own", "one");
    let excluded = write(&home.join("unrelated/robot"), "unrelated", "one");
    // A single busy project cannot gain more turns by using many nested directories.
    for i in 0..super::super::history::TIMELINE_SESSIONS + 5 {
        write(
            &home.join("repos/busy"),
            &format!("busy-{i}"),
            &format!("bucket-{i}"),
        );
    }
    let entries = [json!({"repoRoot":app})];
    let found: Vec<_> = message_files((home, &descriptor), &entries, &[], 0.0, false)
        .into_iter()
        .map(|p| p.path)
        .collect();
    assert_eq!(found.len(), super::super::history::TIMELINE_SESSIONS);
    assert_eq!(found[0], own);
    assert!(found.contains(&quiet));
    assert!(!found.contains(&excluded));
    assert!(message_files((home, &descriptor), &entries, &[], f64::MAX, false).is_empty());
    assert!(
        message_files((home, &descriptor), &entries, &[], 0.0, true)
            .iter()
            .any(|p| p.path == excluded)
    );
}

#[test]
fn codex_history_names_threads_and_leaves_out_automation() {
    let tmp = tempfile::tempdir().unwrap();
    let codex = tmp.path().join(".codex");
    std::fs::create_dir_all(&codex).unwrap();
    rusqlite::Connection::open(codex.join("state_5.sqlite"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE threads (id TEXT, name TEXT, title TEXT, cwd TEXT, created_at INT, updated_at INT, model TEXT, rollout_path TEXT, source TEXT, originator TEXT);
             INSERT INTO threads VALUES ('t1', 'Fix building zoom', 'in the world.. raw prompt', '/repo', 1000, 2000, 'gpt-5', '', 'vscode', 'codex-tui');
             INSERT INTO threads VALUES ('t2', NULL, 'Plain title', '/repo', 1000, 2000, 'gpt-5', '', 'cli', NULL);
             INSERT INTO threads VALUES ('t3', NULL, 'Automation run', '/repo', 1000, 2000, 'gpt-5', '', 'exec', 'codex_exec');
             INSERT INTO threads VALUES ('t4', NULL, 'Runtime-owned execution context: build', '/repo', 1000, 2000, 'gpt-5', '', 'cli', NULL);",
        )
        .unwrap();
    let registry = crate::agents::harnesses::registry(&tmp.path().join("config"));
    let d = registry.get("codex").unwrap();
    let rows = crate::agents::thread_store::history_threads(tmp.path(), d, 0.0);
    let kept: Vec<_> = rows
        .iter()
        .filter(|r| codex_allowed(r))
        .map(|r| parsing::clean_title(first(&[&r["name"], &r["title"]]), "Codex thread"))
        .collect();
    assert_eq!(kept, ["Fix building zoom", "Plain title"]);
}

#[test]
fn fallback_identity_and_title_follow_the_descriptor() {
    let dir = tempfile::tempdir().unwrap();
    let registry = crate::agents::harnesses::registry(dir.path());
    let mut descriptor = registry.get("claude").unwrap().clone();
    descriptor.id = "custom".into();
    descriptor.name = "Custom Tool".into();
    descriptor.label = "custom label".into();
    let path = dir.path().join("session.jsonl");
    std::fs::write(
        &path,
        "{\"type\":\"assistant\",\"timestamp\":\"2026-12-16T00:00:00Z\"}\n",
    )
    .unwrap();
    let row = claude(&path, &descriptor).unwrap();
    assert_eq!(row["harness"], "custom");
    assert_eq!(row["label"], "custom label");
    assert_eq!(row["title"], "Custom Tool session");
}
