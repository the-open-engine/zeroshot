use crate::git_fixture as fixture;
use tempfile::tempdir;
use zeroshot_world_core::repo::connections::snapshot;

#[test]
fn streamed_git_support_bulk_exclusions_shallow_empty_and_live_rename() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.to_str().unwrap();
    fixture::git(root, &["init", "-qb", "main"]);
    assert!(snapshot(path).edges.is_empty());
    // Attribute rules can originate in a bulk commit omitted by the history reducer.
    fixture::stage(root, ".gitattributes", "*.vendor linguist-vendored=true\n");
    for i in 0..31 {
        fixture::stage(root, &format!("bootstrap/{i}.xyz"), "bootstrap");
    }
    fixture::git(root, &["commit", "-qm", "bootstrap"]);
    for i in 0..3 {
        fixture::stage(
            root,
            "notes/guide.md",
            format!("../foreign/engine.xyz\n{i}"),
        );
        fixture::stage(root, "foreign/engine.xyz", format!("line {i}"));
        fixture::stage(root, "Cargo.lock", format!("lock {i}"));
        fixture::stage(root, "CHANGELOG.md", format!("release {i}"));
        fixture::stage(root, "hidden.vendor", format!("secret {i}"));
        fixture::git(root, &["commit", "-qm", "small"]);
    }
    let data = snapshot(path);
    assert!(
        data.commits
            .iter()
            .all(|c| !c.files.iter().any(|p| p.ends_with(".vendor"))),
        "replay must exclude vendored paths even when their attribute rules predate the window"
    );
    let coupled = data
        .edges
        .iter()
        .filter(|e| e.channel == "co_change")
        .collect::<Vec<_>>();
    assert_eq!(coupled.len(), 1, "{coupled:?}");
    assert_eq!(coupled[0].support, 3);
    assert!((coupled[0].score - 1.0).abs() < 1e-10);
    assert!(
        data.edges
            .iter()
            .any(|e| e.channel == "reference" && e.target == "foreign/engine.xyz")
    );
    for i in 0..35 {
        fixture::stage(root, &format!("bulk/file{i}.txt"), "bulk");
    }
    fixture::stage(root, "notes/guide.md", "../foreign/engine.xyz bulk");
    fixture::stage(root, "foreign/engine.xyz", "bulk");
    fixture::git(root, &["commit", "-qm", "bulk"]);
    assert_eq!(
        snapshot(path)
            .edges
            .iter()
            .find(|e| e.channel == "co_change")
            .unwrap()
            .support,
        3
    );
    fixture::git(root, &["mv", "foreign/engine.xyz", "foreign/moved.xyz"]);
    assert!(
        !snapshot(path)
            .edges
            .iter()
            .any(|e| e.channel == "reference")
    );
    fixture::write(root, "notes/guide.md", "../foreign/moved.xyz");
    assert!(
        snapshot(path)
            .edges
            .iter()
            .any(|e| e.channel == "reference" && e.target == "foreign/moved.xyz")
    );
    // Deleted paths remain in the historical co-change channel for replay.
    assert!(
        snapshot(path)
            .commits
            .iter()
            .any(|c| c.files.iter().any(|p| p == "foreign/engine.xyz"))
    );
    let shallow = tempdir().unwrap();
    fixture::git(
        root,
        &[
            "clone",
            "-q",
            "--depth=1",
            &format!("file://{path}"),
            shallow.path().to_str().unwrap(),
        ],
    );
    let data = snapshot(shallow.path().to_str().unwrap());
    assert!(data.commits.is_empty());
    assert!(data.edges.iter().all(|e| e.channel == "reference"));
}

#[path = "connections_tests/connection_revision.rs"]
mod connection_revision;
