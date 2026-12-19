use super::{Index, attach_agents, is_internal_data_path};
use crate::host::{Host, default_host, run_strings};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn init_repo(base: &Path, name: &str) -> std::path::PathBuf {
    let dir = base.join(name);
    fs::create_dir_all(&dir).unwrap();
    for args in [
        &["git", "init", "-q", "-b", "main"][..],
        &[
            "git",
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ][..],
    ] {
        let res = default_host().run(&run_strings(args), Some(&dir), 10, None);
        assert!(res.ok(), "git {args:?}: {}", res.text());
    }
    dir.canonicalize().unwrap()
}

fn ensure(entries: &mut Vec<Value>, root: &str) -> String {
    let name = Path::new(root).file_name().unwrap().to_str().unwrap();
    entries.push(json!({"factory": name, "repoRoot": root, "kind": "repo"}));
    name.into()
}

#[test]
fn skips_internal_data_and_cache_paths() {
    assert!(is_internal_data_path(
        "/Users/alice/.local/share/zeroshot-world-issue18-uiverify/fixture/project"
    ));
    assert!(is_internal_data_path("/Users/alice/.cache/tool/repo"));
    assert!(is_internal_data_path(
        "/Users/alice/Library/Caches/test/repo"
    ));
    assert!(is_internal_data_path("/work/app/node_modules/pkg"));
    assert!(is_internal_data_path("/work/repo/target/review/fixture"));
    assert!(!is_internal_data_path("/Users/alice/repos/zeroshot-world"));
    assert!(!is_internal_data_path("/var/folders/ab/tmp123/my-repo"));
}

fn add_worktree(repo: &Path, target: &Path, branch: &str) -> std::path::PathBuf {
    let add = default_host().run(
        &run_strings(&[
            "git",
            "worktree",
            "add",
            "-q",
            "-b",
            branch,
            target.to_str().unwrap(),
        ]),
        Some(repo),
        10,
        None,
    );
    assert!(add.ok(), "{}", add.text());
    target.canonicalize().unwrap()
}

#[test]
fn recent_tool_paths_override_listed_workspace_cwd_and_respect_ties() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace = init_repo(tmp.path(), "open-engine");
    let alpha = init_repo(tmp.path(), "alpha");
    let beta = init_repo(tmp.path(), "beta");
    let unlisted = init_repo(tmp.path(), "helper-mcp");
    let wt = add_worktree(&alpha, &tmp.path().join("alpha-wt"), "feat/routing");

    fs::create_dir_all(wt.join("crates")).unwrap();
    fs::write(wt.join("crates/a.rs"), "").unwrap();
    fs::write(wt.join("crates/b.rs"), "").unwrap();
    fs::write(workspace.join("AGENTS.md"), "").unwrap();
    fs::write(beta.join("README.md"), "").unwrap();
    fs::write(unlisted.join("creds.json"), "").unwrap();

    let entries = vec![
        json!({"factory": "alpha", "kind": "repo", "repoRoot": alpha}),
        json!({"factory": "beta", "kind": "repo", "repoRoot": beta}),
        json!({"factory": "open-engine", "kind": "repo", "repoRoot": workspace}),
    ];
    let index = Index::build(&entries, &[]);

    let from_ws = index.resolve(&json!({
        "cwd": workspace,
        "_paths": [workspace.join("AGENTS.md"), wt.join("crates/a.rs"), wt.join("crates/b.rs")]
    }));
    assert_eq!(from_ws.target.as_deref(), Some("alpha"));
    assert_eq!(from_ws.from.as_deref(), Some("open-engine"));
    assert_eq!(
        from_ws.info.as_ref().map(|i| i.checkout_root.as_str()),
        wt.to_str()
    );

    let tied = index.resolve(&json!({
        "cwd": alpha,
        "_paths": [wt.join("crates/a.rs"), beta.join("README.md")]
    }));
    assert_eq!(tied.target.as_deref(), Some("alpha"));
    assert_eq!(tied.from, None);

    let switched = index.resolve(&json!({
        "cwd": workspace,
        "_paths": [beta.join("README.md"), wt.join("crates/a.rs")]
    }));
    assert_eq!(switched.target.as_deref(), Some("alpha"));

    let helper = index.resolve(&json!({
        "cwd": workspace,
        "_paths": [unlisted.join("creds.json")]
    }));
    assert_eq!(helper.target.as_deref(), Some("open-engine"));
    assert_eq!(helper.from, None);
}

fn workspace_and_alpha(base: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let workspace = init_repo(base, "open-engine");
    let alpha = init_repo(base, "alpha");
    fs::write(alpha.join("lib.rs"), "").unwrap();
    (workspace, alpha)
}

#[test]
fn agy_history_extracts_paths_from_tool_call_args_and_arguments() {
    let tmp = tempfile::tempdir().unwrap();
    let log = tmp
        .path()
        .join("conv-1234/.system_generated/logs/transcript.jsonl");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(
        &log,
        format!(
            "{}\n{}\n",
            json!({
                "created_at": "2026-12-09T11:00:00Z",
                "tool_calls": [{"name": "edit_file", "args": {"Path": "\"/Users/alice/repos/alpha/src/main.rs\""}}]
            }),
            json!({
                "created_at": "2026-12-09T11:01:00Z",
                "tool_calls": [{"name": "read_file", "arguments": {"Path": "/Users/alice/repos/beta/lib.rs"}}]
            }),
        ),
    )
    .unwrap();
    let session = crate::agents::sessions::agy(&log).unwrap();
    assert_eq!(
        session["_paths"],
        json!([
            "/Users/alice/repos/alpha/src/main.rs",
            "/Users/alice/repos/beta/lib.rs"
        ])
    );
}

#[test]
fn multi_tick_promotion_keeps_workspace_agents_routed_to_active_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let (workspace, alpha) = workspace_and_alpha(tmp.path());
    let agents = [
        json!({"id": "codex:1", "harness": "codex", "state": "working", "cwd": workspace, "recent": [], "_paths": []}),
        json!({"id": "agy:2", "harness": "antigravity", "state": "working", "cwd": workspace, "recent": [], "_paths": [alpha.join("lib.rs")]}),
    ];
    // Zero config: an agent at the workspace root that edits a sibling brings in only that sibling.
    let mut entries = vec![];
    let rows = attach_agents(&agents[1..], &mut entries, &[], true, &mut ensure);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["factory"], "alpha");
    assert_eq!(rows[0]["attachedTo"], "alpha");
    assert_eq!(rows[0]["routedFrom"], "open-engine");

    let mut entries = vec![json!({"factory": "alpha", "kind": "repo", "repoRoot": alpha})];
    let tick1 = attach_agents(&agents, &mut entries, &[], true, &mut ensure);
    assert!(entries.iter().any(|e| e["factory"] == "open-engine"));
    assert_eq!(
        tick1.iter().find(|a| a["id"] == "agy:2").unwrap()["attachedTo"],
        "alpha"
    );

    // Tick 2 runs with open-engine now present in entries; agy:2 must stay on alpha.
    let tick2 = attach_agents(&agents, &mut entries, &[], true, &mut ensure);
    let agy = tick2.iter().find(|a| a["id"] == "agy:2").unwrap();
    assert_eq!(agy["attachedTo"], "alpha");
    assert_eq!(agy["routedFrom"], "open-engine");
    assert_eq!(
        tick2.iter().find(|a| a["id"] == "codex:1").unwrap()["attachedTo"],
        "open-engine"
    );
}

fn touch_files(root: &Path, rels: &[&str]) {
    for rel in rels {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "").unwrap();
    }
}

struct WorktreeEnv {
    _tmp: tempfile::TempDir,
    workspace: std::path::PathBuf,
    repo: std::path::PathBuf,
    wt: std::path::PathBuf,
    other: std::path::PathBuf,
    entries: Vec<Value>,
}

fn worktree_env(repo_files: &[&str], wt_files: &[&str]) -> WorktreeEnv {
    let tmp = tempfile::tempdir().unwrap();
    let workspace = init_repo(tmp.path(), "open-engine");
    let repo = init_repo(tmp.path(), "world");
    let wt = add_worktree(&repo, &tmp.path().join("world-wt"), "feat/wt");
    let other = init_repo(tmp.path(), "company");
    touch_files(&repo, repo_files);
    touch_files(&wt, wt_files);
    touch_files(&other, &["docs/routing.md"]);
    let entries = vec![
        json!({"factory": "world", "kind": "repo", "repoRoot": repo, "folders": [{"name": "crates"}, {"name": "web"}, {"name": "docs"}]}),
        json!({"factory": "company", "kind": "repo", "repoRoot": other, "folders": [{"name": "docs"}]}),
        json!({"factory": "open-engine", "kind": "repo", "repoRoot": workspace, "folders": []}),
    ];
    WorktreeEnv {
        _tmp: tmp,
        workspace,
        repo,
        wt,
        other,
        entries,
    }
}

#[test]
fn recent_work_keeps_file_and_folder_consistent_across_summaries_and_build_artifacts() {
    let mut env = worktree_env(
        &[
            "crates/core/lib.rs",
            "web/src/app.ts",
            "web/dist/app.js",
            "target/debug/world",
        ],
        &["web/src/labels.ts"],
    );
    let (workspace, repo, wt, other) = (&env.workspace, &env.repo, &env.wt, &env.other);

    let agents = [
        json!({
            "id": "agy:summary", "harness": "antigravity", "state": "working", "cwd": workspace,
            "recent": [
                {"kind": "read_file", "text": repo.join("crates/core/lib.rs"), "_paths": [repo.join("crates/core/lib.rs")]},
                {"kind": "run_command", "text": "Inspect web source", "_paths": [repo.join("web/src/app.ts"), repo.join("web")]},
            ],
            "_paths": [repo.join("crates/core/lib.rs"), repo.join("web/src/app.ts")]
        }),
        json!({
            "id": "agy:fallback", "harness": "antigravity", "state": "working", "cwd": workspace,
            "recent": [{"kind": "update_steps", "text": "Verify build (2/3)"}],
            "_paths": [wt.join("web/src/labels.ts"), repo.join("target/debug/world"), repo.join("web/dist/app.js")]
        }),
        json!({
            "id": "claude:folder-switch", "harness": "claude", "state": "working", "cwd": workspace,
            "recent": [
                {"kind": "Read", "text": other.join("docs/routing.md"), "_paths": [other.join("docs/routing.md")]},
                {"kind": "Read", "text": repo.join("crates/core/lib.rs"), "_paths": [repo.join("crates/core/lib.rs")]},
                {"kind": "Bash", "text": format!("cd {}/web && npm test", wt.display()), "_paths": [wt.join("web")]},
            ],
            "_paths": [repo.join("crates/core/lib.rs"), wt.join("web"), repo.join("target/debug/world")]
        }),
    ];

    let rows = attach_agents(&agents, &mut env.entries, &[], false, &mut ensure);
    let summary = rows.iter().find(|a| a["id"] == "agy:summary").unwrap();
    assert_eq!(summary["folder"], "web");
    assert_eq!(summary["file"], "web/src/app.ts");
    assert!(summary["recent"][1].get("_paths").is_none());

    let fallback = rows.iter().find(|a| a["id"] == "agy:fallback").unwrap();
    assert_eq!(fallback["attachedTo"], "world");
    assert_eq!(fallback["branch"], "feat/wt");
    assert_eq!(fallback["folder"], "web");
    assert_eq!(fallback["file"], "web/src/labels.ts");

    let switched = rows
        .iter()
        .find(|a| a["id"] == "claude:folder-switch")
        .unwrap();
    assert_eq!(switched["folder"], "web");
    assert!(switched.get("file").is_none());
}

#[test]
fn worktree_branch_and_location_survive_scratch_noise_and_relative_commands() {
    let mut env = worktree_env(
        &["target/debug/world"],
        &["web/src/labels.ts", "web/tests/agent-motion.test.ts"],
    );
    let (workspace, repo, wt) = (&env.workspace, &env.repo, &env.wt);
    let mut noisy_paths = vec![json!(wt.join("web/src/labels.ts"))];
    for i in 0..15 {
        noisy_paths.push(json!(format!("/nonexistent/scratch/shot-{i}.png")));
    }
    noisy_paths.push(json!(repo));
    noisy_paths.push(json!(repo.join("target/debug/world")));
    let agents = [
        json!({
            "id": "agy:noisy", "harness": "antigravity", "state": "working", "cwd": workspace,
            "recent": [{"kind": "run_command", "text": "Capture screenshots"}],
            "_paths": noisy_paths
        }),
        json!({
            "id": "claude:rel-cmd", "harness": "claude", "state": "working", "cwd": wt,
            "recent": [{"kind": "Bash", "text": "npx tsx --test web/tests/agent-motion.test.ts"}],
            "_paths": []
        }),
    ];
    let rows = attach_agents(&agents, &mut env.entries, &[], false, &mut ensure);
    let noisy = rows.iter().find(|a| a["id"] == "agy:noisy").unwrap();
    assert_eq!(noisy["branch"], "feat/wt");
    assert_eq!(noisy["folder"], "web");
    assert_eq!(noisy["file"], "web/src/labels.ts");
    let rel_cmd = rows.iter().find(|a| a["id"] == "claude:rel-cmd").unwrap();
    assert_eq!(rel_cmd["folder"], "web");
    assert_eq!(rel_cmd["file"], "web/tests/agent-motion.test.ts");
}

#[test]
fn parsing_windows_tool_paths_retains_drive_and_verbatim_paths() {
    for path in [
        r"C:\Users\runner\AppData\Local\Temp\repo\src\main.rs",
        "D:/workspace/repo/src/main.rs",
        r"\\?\C:\Users\runner\AppData\Local\Temp\repo\src\main.rs",
    ] {
        assert_eq!(
            crate::agents::parsing::named_files(&json!({"Path": path})),
            vec![path],
            "typed local transcript path must survive parsing"
        );
    }
}

#[test]
fn parsing_paths_ignores_edit_body_code_and_unanchored_tilde() {
    let args = json!({"CommandLine": "cat \"/Users/alice/repos/world/web/src/app.ts\" && echo \"/Users/alice/repos/world/web/dist\\\" HEAD~1 ~~strike~~"});
    assert_eq!(
        crate::agents::parsing::paths(&args),
        vec![
            "/Users/alice/repos/world/web/src/app.ts",
            "/Users/alice/repos/world/web/dist"
        ]
    );
    let edit = json!({
        "file_path": "/Users/alice/repos/world/crates/core/tests.rs",
        "old_string": "let p = \"/Users/alice/repos/company/docs/a.md\";",
        "new_string": "let p = \"/Users/alice/repos/world/web/src/app.ts\";"
    });
    assert_eq!(
        crate::agents::parsing::paths(&edit),
        vec!["/Users/alice/repos/world/crates/core/tests.rs"]
    );
    let win = json!({
        "file_path": r"C:\Users\alice\repos\world\docs\guide.md",
        "CommandLine": r#"cat "\\?\D:\a\zeroshot\world\src\app.ts""#
    });
    assert_eq!(
        crate::agents::parsing::named_files(&win),
        vec![
            r"\\?\D:\a\zeroshot\world\src\app.ts",
            r"C:\Users\alice\repos\world\docs\guide.md"
        ]
    );
}

#[test]
fn adversarial_routing_guards_health_leaks_trailing_slashes_prose_and_edits() {
    let mut env = worktree_env(
        &["web/dist/app.js", "Cargo.toml"],
        &["web/src/app.ts", "crates/core/lib.rs"],
    );
    let (workspace, repo, wt, other) = (&env.workspace, &env.repo, &env.wt, &env.other);

    let agents = [
        json!({
            "id": "agy:health-slash", "harness": "antigravity", "state": "working", "cwd": workspace,
            "healthEvidence": [{"kind": "read_file", "text": "x", "_paths": ["/secret/env"]}],
            "recent": [
                {"kind": "read_file", "text": "Inspect web", "_paths": [format!("{}/web/src/app.ts", wt.display()), format!("{}/web/", wt.display())]},
                {"kind": "run_command", "text": "Read docs/routing.md", "_paths": [other.join("docs/routing.md")]},
                {"kind": "run_command", "text": "node web/dist/app.js", "_paths": [repo.join("web/dist/app.js")]},
                {"kind": "run_command", "text": "Check web/mobile spacing and git push origin docs/update"},
                {"kind": "Agent", "text": "Review crates/core/lib.rs"},
                {"kind": "health", "text": "error at docs/limits.md"},
            ],
            "_paths": [wt.join("web/src/app.ts"), repo.join("web/dist/app.js")]
        }),
        json!({
            "id": "codex:patch", "harness": "codex", "state": "working", "cwd": wt,
            "recent": [
                {"kind": "apply_patch", "text": "*** Begin Patch", "editPaths": ["Cargo.toml"]},
            ],
            "_paths": [wt.join("web/src/app.ts")]
        }),
        json!({
            "id": "claude:line-and-edit", "harness": "claude", "state": "working", "cwd": wt,
            "recent": [
                {"kind": "Bash", "text": "rg foo crates/core/lib.rs:42 && echo ../docs/a.md"},
            ],
            "_paths": []
        }),
    ];
    let rows = attach_agents(&agents, &mut env.entries, &[], false, &mut ensure);
    let h = rows.iter().find(|a| a["id"] == "agy:health-slash").unwrap();
    assert!(h["healthEvidence"][0].get("_paths").is_none());
    assert_eq!(h["folder"], "web");
    assert_eq!(h["file"], "web/src/app.ts");

    let patch = rows.iter().find(|a| a["id"] == "codex:patch").unwrap();
    assert!(patch["folder"].is_null());
    assert_eq!(patch["file"], "Cargo.toml");

    let line = rows
        .iter()
        .find(|a| a["id"] == "claude:line-and-edit")
        .unwrap();
    assert_eq!(line["folder"], "crates");
    assert_eq!(line["file"], "crates/core/lib.rs");
}

#[test]
fn command_naming_its_checkout_still_reads_relative_files_from_its_text() {
    let mut env = worktree_env(&["docs/architecture.md", "crates/core/lib.rs"], &[]);
    let (workspace, repo) = (&env.workspace, &env.repo);
    let agents = [json!({
        "id": "claude:cd-first", "harness": "claude", "state": "working", "cwd": workspace,
        "recent": [
            {"kind": "Bash", "text": format!("cd {} && python3 - <<'EOF'\np='docs/architecture.md'\nEOF", repo.display()), "_paths": [repo]},
            {"kind": "Bash", "text": format!("cd {} && cargo test", repo.display()), "_paths": [repo]},
        ],
        "_paths": [repo]
    })];
    let rows = attach_agents(&agents, &mut env.entries, &[], false, &mut ensure);
    let agent = rows.iter().find(|a| a["id"] == "claude:cd-first").unwrap();
    assert_eq!(agent["attachedTo"], "world");
    assert_eq!(agent["recent"][0]["folder"], "docs");
    assert_eq!(agent["folder"], "docs");
    assert_eq!(agent["file"], "docs/architecture.md");
}
