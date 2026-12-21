use crate::git_fixture as fixture;
use std::collections::BTreeMap;
use tempfile::tempdir;
use zeroshot_world_core::repo::{
    settlement::git_head,
    village::{ActiveFile, TileQuery, Villages},
};

fn parcels(path: &str, active_files: &[ActiveFile]) -> BTreeMap<String, Vec<(i64, i8)>> {
    let store = Villages::default();
    let head = git_head(path, "HEAD").unwrap();
    let (status, root) = store.get(
        path,
        &head,
        TileQuery {
            grouping: None,
            version: None,
            ids: &[],
            active_files,
            paths: &[],
        },
    );
    assert_eq!(status, 200);
    let mut ids = vec![root["root"]["id"].as_u64().unwrap() as usize];
    let mut parcels = BTreeMap::new();
    while let Some(id) = ids.pop() {
        let (status, page) = store.get(
            path,
            &head,
            TileQuery {
                grouping: None,
                version: root["version"].as_str(),
                ids: &[id],
                active_files,
                paths: &[],
            },
        );
        assert_eq!(status, 200);
        let tile = &page["tiles"][id.to_string()];
        ids.extend(
            tile["wards"]
                .as_array()
                .unwrap()
                .iter()
                .map(|w| w["id"].as_u64().unwrap() as usize),
        );
        for lot in tile["lots"].as_array().unwrap() {
            parcels.insert(
                lot["path"].as_str().unwrap().into(),
                serde_json::from_value(lot["states"].clone()).unwrap(),
            );
        }
    }
    parcels
}

#[test]
fn union_preserves_rename_retirement_and_ignores_generated_or_untracked_noise() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.to_str().unwrap();
    fixture::git(root, &["init", "-qb", "main"]);
    fixture::stage(root, "deep/src/old.xyz", "some text\n");
    fixture::stage(root, "docs only.md", "hello");
    fixture::stage(root, ".gitignore", "scratch/\n");
    fixture::stage(root, ".gitattributes", "*.vendor linguist-vendored=true\n");
    fixture::stage(root, "data/examples.vendor", "hidden");
    fixture::stage(root, "vendor/auto.rs", "vendored");
    fixture::git(root, &["commit", "-qm", "founding"]);
    fixture::git(root, &["mv", "deep/src/old.xyz", "deep/src/new.xyz"]);
    fixture::git(root, &["commit", "-qm", "move"]);
    fixture::write(root, "scratch/hidden", "ignored");
    fixture::write(root, "deep/src/new house.txt", "hello");
    let paths = parcels(path, &[]);
    assert_eq!(
        paths["deep/src/old.xyz"]
            .iter()
            .map(|v| v.1)
            .collect::<Vec<_>>(),
        [0, -1]
    );
    assert_eq!(paths["deep/src/new.xyz"].last().unwrap().1, 0);
    assert!(!paths.contains_key("data/examples.vendor") && !paths.contains_key("vendor/auto.rs"));
    assert_eq!(
        paths["deep/src/new house.txt"],
        [(8_640_000_000_000_000, 0)]
    );
    assert!(!paths.contains_key("scratch/hidden"));
    let clone = tempdir().unwrap();
    fixture::git(
        root,
        &[
            "clone",
            "--quiet",
            "--depth=1",
            &format!("file://{path}"),
            clone.path().to_str().unwrap(),
        ],
    );
    let shallow = parcels(clone.path().to_str().unwrap(), &[]);
    assert!(shallow.contains_key("deep/src/new.xyz") && !shallow.contains_key("deep/src/old.xyz"));
}

#[test]
fn new_agent_files_from_linked_worktrees_share_one_live_plot() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("source");
    std::fs::create_dir(&root).unwrap();
    fixture::git(&root, &["init", "-qb", "main"]);
    fixture::stage(&root, ".gitignore", "*.ignored\n");
    fixture::git(&root, &["commit", "-qm", "founding"]);
    let worktree = dir.path().join("agent");
    fixture::git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent",
            worktree.to_str().unwrap(),
        ],
    );
    fixture::write(&worktree, "new.xyz", "hello\n");
    fixture::write(&worktree, "secret.ignored", "ignore me");
    let files = [
        "new.xyz",
        "new.xyz",
        "secret.ignored",
        "../source/.git/config",
    ]
    .map(|p| ActiveFile {
        checkout: worktree.to_string_lossy().into(),
        path: p.into(),
    });
    let paths = parcels(root.to_str().unwrap(), &files);
    assert_eq!(paths["new.xyz"], [(8_640_000_000_000_000, 0)]);
    assert_eq!(paths.len(), 2);
}

#[test]
fn remote_head_directories_stay_alive_when_local_checkout_is_behind() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.to_str().unwrap();
    fixture::git(root, &["init", "-qb", "main"]);
    fixture::stage(root, "docs/guide.md", "hello\n");
    fixture::git(root, &["commit", "-qm", "base"]);
    fixture::git(root, &["checkout", "-qb", "ahead"]);
    fixture::stage(root, "asp/core.rs", "fn main() {}\n");
    fixture::stage(root, "src/engine.rs", "pub fn run() {}\n");
    fixture::git(root, &["commit", "-qm", "remote ahead"]);
    let ahead_head = git_head(path, "ahead").unwrap();
    fixture::git(root, &["checkout", "-q", "main"]);
    // Simulate a dirty edit on the older checkout without touching remote-only directories.
    fixture::write(root, "docs/guide.md", "hello\n".repeat(25));

    let store = Villages::default();
    let (status, root_page) = store.get(
        path,
        &ahead_head,
        TileQuery {
            grouping: None,
            version: None,
            ids: &[],
            active_files: &[],
            paths: &[],
        },
    );
    assert_eq!(status, 200);
    let root_id = root_page["root"]["id"].as_u64().unwrap().to_string();
    let wards = root_page["tiles"][&root_id]["wards"].as_array().unwrap();
    for name in ["asp", "src", "docs"] {
        let ward = wards
            .iter()
            .find(|w| w["path"] == name)
            .unwrap_or_else(|| panic!("missing ward {name}"));
        assert!(
            ward["alive"].as_u64().unwrap() > 0,
            "ward {name} should stay alive when local checkout is behind settlement head"
        );
    }
}
