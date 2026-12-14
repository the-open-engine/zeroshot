//! Exercise promotion through the CLI, without explicit targets or registered siblings.
use super::*;

fn fixture() -> (Fixture, PathBuf, PathBuf) {
    let mut f = Fixture::new();
    let primary = f.cwd.clone();
    let storage = f.root.join("storage");
    git(
        &primary,
        &["init", "--separate-git-dir", storage.to_str().unwrap()],
    );
    fs::create_dir(primary.join("src")).unwrap();
    fs::write(primary.join("src/shared.rs"), "fn main() {}\n").unwrap();
    git(&primary, &["add", "src/shared.rs"]);
    git(
        &primary,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "base",
        ],
    );
    git(&primary, &["branch", "-M", "main"]);
    f.cwd = f.root.join("unrelated");
    fs::create_dir(&f.cwd).unwrap();
    (f, primary, storage)
}

fn history(f: &Fixture, primary: &Path) {
    write(
        &f.home.join(".claude/projects/history/recent.jsonl"),
        json!({"type":"user", "cwd":primary, "timestamp":host::fmt_iso_secs(time::OffsetDateTime::now_utc()),
            "message":{"content":"Update src/shared.rs"}}),
    );
}

fn evidence(f: &Fixture, primary: &Path, source: &str) {
    match source {
        "history" => history(f, primary),
        "run" | "finished" => {
            let id = start_run(f, primary);
            if source == "finished" {
                write(
                    &f.home.join("runs"),
                    json!({"runs":[{"runId":id,"cwd":primary,
                    "title":"Completed feature","status":{"phase":"finished"}}]}),
                );
            }
        }
        _ => unreachable!(),
    }
}

fn assert_checkout(data: &Value, primary: &Path, storage: &Path) {
    let factories = data["factories"].as_array().unwrap();
    assert_eq!(factories.len(), 1, "{data}");
    let factory = &factories[0];
    assert_eq!(factory["repoRoot"], json!(storage));
    assert_eq!(factory["checkoutRoot"], json!(primary));
    assert_eq!(factory["branch"], "main");
}

#[test]
fn automatic_promotion_preserves_checkout_for_recorded_sessions_and_runs() {
    for source in ["history", "run", "finished"] {
        let (f, primary, storage) = fixture();
        evidence(&f, &primary, source);
        let automatic = f.snapshot(&[]);
        assert_checkout(&automatic, &primary, &storage);
        if source == "history" {
            // An explicit target does not depend on the evidence: check it once.
            let explicit = f.snapshot(&[primary.to_str().unwrap()]);
            assert_checkout(&explicit, &primary, &storage);
        }
    }
}
