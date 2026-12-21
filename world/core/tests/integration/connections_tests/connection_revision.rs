use super::fixture;
use std::path::Path;
use tempfile::tempdir;
use zeroshot_world_core::{
    host::{Host, default_host, run_strings},
    repo::settlement::git_head,
    world::{WorldConfig, snapshot_once},
};

fn observe(root: &Path, canonical: &str, target: &str, commits: usize) -> serde_json::Value {
    let status = default_host().run(
        &run_strings(&["git", "status", "--porcelain"]),
        Some(root),
        5,
        None,
    );
    assert!(
        status.ok() && status.out.is_empty(),
        "fixture must be clean"
    );
    let data = snapshot_once(
        &WorldConfig::new(root.join("config")).paths(std::sync::Arc::new({
            let path = root.to_string_lossy().into_owned();
            move || vec![path.clone()]
        })),
        Some(vec![]),
    );
    let entry = &data["factories"][0];
    assert_eq!(
        entry["settlement"]["head"], canonical,
        "canonical settlement stays fixed"
    );
    let connections = &entry["connections"];
    let references = connections["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["channel"] == "reference")
        .collect::<Vec<_>>();
    assert_eq!(references.len(), 1);
    assert_eq!(references[0]["source"], "source.txt");
    assert_eq!(references[0]["target"], target);
    assert_eq!(connections["commits"].as_array().unwrap().len(), commits);
    connections.clone()
}

#[test]
fn complete_snapshot_tracks_clean_checkout_commits_and_branch_switches_with_fixed_origin() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture::git(root, &["init", "-qb", "main"]);
    fixture::stage(root, "source.txt", "alpha.txt");
    fixture::stage(root, "alpha.txt", "");
    fixture::stage(root, "bravo.txt", "");
    fixture::git(root, &["commit", "-qm", "base"]);
    let canonical = git_head(root.to_str().unwrap(), "HEAD").unwrap();
    fixture::git(
        root,
        &["update-ref", "refs/remotes/origin/main", &canonical],
    );
    fixture::git(root, &["branch", "old", &canonical]);
    observe(root, &canonical, "alpha.txt", 1);
    // The edit and commit both happen between background snapshot refreshes.
    fixture::stage(root, "source.txt", "bravo.txt");
    fixture::git(root, &["commit", "-qm", "local reference change"]);
    let warm = observe(root, &canonical, "bravo.txt", 2);
    fixture::git(root, &["checkout", "-q", "old"]);
    observe(root, &canonical, "alpha.txt", 1);
    fixture::git(root, &["checkout", "-q", "main"]);
    observe(root, &canonical, "bravo.txt", 2);
    let clone = tempdir().unwrap();
    fixture::git(
        root,
        &[
            "clone",
            "-q",
            root.to_str().unwrap(),
            clone.path().to_str().unwrap(),
        ],
    );
    fixture::git(
        clone.path(),
        &["update-ref", "refs/remotes/origin/main", &canonical],
    );
    let cold = observe(clone.path(), &canonical, "bravo.txt", 2);
    for key in ["edges", "rollups", "commits"] {
        assert_eq!(warm[key], cold[key], "warm/cold {key}");
    }
}
