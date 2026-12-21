use super::*;

#[test]
fn normalized_support_decay_and_replay_boundary() {
    let day = 86_400_000;
    let commits: Vec<_> = (1..=3)
        .map(|i| Commit {
            at: i * day,
            files: vec!["a.xyz".into(), "b.md".into()],
        })
        .collect();
    assert!(scores(&commits, 3 * day - 1).is_empty());
    let edge = &scores(&commits, 3 * day)[0];
    assert!((edge.score - 1.0).abs() < 1e-10);
    assert_eq!(edge.support, 3);
    let mut independent = commits.clone();
    independent.push(Commit {
        at: 4 * day,
        files: vec!["a.xyz".into()],
    });
    assert!(scores(&independent, 4 * day)[0].score < edge.score);
    assert!(scores(&commits, 734 * day).is_empty());
    assert_eq!(scores(&commits, 731 * day)[0].support, 3);
}
fn change(path: &str, text: &str) -> (String, Option<Vec<u8>>) {
    (path.into(), Some(text.as_bytes().to_vec()))
}
#[test]
fn paths_and_file_names_resolve_from_any_language() {
    let mut index = ReferenceIndex::default();
    index.update(vec![
        change("rust/index.rs", ""),
        change("web/index.ts", ""),
        change("python/__init__.py", ""),
        change("docs/architecture.md", ""),
        change("alien/service.xyz", ""),
        change(
            "web/source.ts",
            "../rust/index.rs python/__init__ architecture.md. service.xyz index __init__",
        ),
    ]);
    let edges = index.edges();
    assert_eq!(edges.len(), 4, "{edges:?}");
    assert!(!edges.iter().any(|e| e.target == "web/index.ts"));
    index.update(vec![change("other/service.xyz", "")]);
    assert_eq!(
        index.edges().len(),
        3,
        "a second file of the same name makes the name ambiguous"
    );
    index.update(vec![("other/service.xyz".into(), None)]);
    assert_eq!(index.edges().len(), 4);
}
fn targets(index: &ReferenceIndex, source: &str) -> Vec<String> {
    let mut found: Vec<_> = index
        .edges()
        .into_iter()
        .filter(|e| e.source == source)
        .map(|e| e.target)
        .collect();
    found.sort();
    found
}
#[test]
fn a_word_is_a_reference_only_where_the_text_imports_it() {
    let mut index = ReferenceIndex::default();
    index.update(vec![
        change("core/src/time.rs", ""),
        change("core/src/host.rs", ""),
        change("core/src/repo/mod.rs", ""),
        change("core/src/repo/settlement.rs", ""),
        change("core/src/repo/scan.rs", ""),
        change("web/src/time.ts", ""),
        change("web/src/camera.ts", ""),
        change("app/models.py", ""),
        change("app/utils.py", ""),
        // Prose and variables that merely share a file's name point at nothing.
        change(
            "web/src/loop.ts",
            "const time = host.now(); // settlement scan camera models\nimport { camera } from './camera.js';",
        ),
        change("docs/notes.md", "the host keeps time for each settlement"),
        // Module paths and import words do, within one language.
        change(
            "core/src/world.rs",
            "use crate::repo::settlement::git_head;\nlet out = host::run(cmd);",
        ),
        change("core/src/repo/git.rs", "use super::scan;\nmod settlement;"),
        change("app/views.py", "from app.models import User\nimport utils"),
    ]);
    assert_eq!(targets(&index, "web/src/loop.ts"), ["web/src/camera.ts"]);
    assert!(targets(&index, "docs/notes.md").is_empty());
    assert_eq!(
        targets(&index, "core/src/world.rs"),
        [
            "core/src/host.rs",
            "core/src/repo/mod.rs",
            "core/src/repo/settlement.rs"
        ]
    );
    assert_eq!(
        targets(&index, "core/src/repo/git.rs"),
        ["core/src/repo/scan.rs", "core/src/repo/settlement.rs"]
    );
    assert_eq!(
        targets(&index, "app/views.py"),
        ["app/models.py", "app/utils.py"]
    );
}
#[test]
fn rename_and_single_file_edit_use_reverse_postings_without_rescanning() {
    let mut index = ReferenceIndex::default();
    index.update(vec![
        change("source.txt", "target.xyz"),
        change("target.xyz", ""),
        change("other.txt", "nothing"),
    ]);
    assert_eq!(index.edges().len(), 1);
    let before = (index.scanned, index.resolved);
    index.update(vec![change("target.xyz", "unrelated")]);
    assert_eq!(
        (index.scanned - before.0, index.resolved - before.1),
        (1, 1)
    );
    let before = index.scanned;
    index.update(vec![("target.xyz".into(), None), change("renamed.xyz", "")]);
    assert!(index.edges().is_empty());
    assert_eq!(index.scanned - before, 1);
    index.update(vec![change("source.txt", "renamed.xyz")]);
    assert_eq!(index.edges()[0].target, "renamed.xyz");
}
#[test]
fn noisy_hubs_binary_oversize_and_docs_only() {
    let mut index = ReferenceIndex::default();
    index.update(vec![
        change("docs/guide.md", "./tutorial.md"),
        change("docs/tutorial.md", "guide.md"),
        change("README.md", "docs/guide.md"),
        change("CODEOWNERS", "docs/guide.md"),
        change("package.json", "docs/guide.md"),
        change("Cargo.lock", "docs/guide.md"),
        ("binary.xyz".into(), Some(b"guide.md\0".to_vec())),
        ("huge.txt".into(), Some(b"guide.md ".repeat(100_000))),
    ]);
    assert_eq!(index.edges().len(), 2);
    assert!(index.edges().iter().all(|e| e.source.starts_with("docs/")));
}
#[test]
fn lca_exclusive_rollup_and_degree_caps_keep_channels_separate() {
    let mut edges = vec![];
    for i in 0..20 {
        edges.push(Edge::reference("src/a/one.rs", &format!("src/b{i}/two.md")));
    }
    let mut coupled = edges[0].clone();
    coupled.channel = "co_change".into();
    edges.push(coupled);
    edges.push(Edge::reference("docs/one.md", "docs/two.md"));
    let rolled = rollup(&edges, 6);
    assert_eq!(
        rolled
            .iter()
            .filter(|e| e.source == "src/a" && e.channel == "reference")
            .count(),
        6
    );
    assert_eq!(
        rolled.iter().filter(|e| e.channel == "co_change").count(),
        1
    );
    assert!(rolled.iter().any(|e| e.source == "docs/one.md"));
    assert!(!rolled.iter().any(|e| e.source == "src"));
}
#[test]
fn rollup_matches_shared_cross_runtime_contract() {
    let cases: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../web/tests/fixtures/connection-rollup.json"
    )))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let mut edges: Vec<Edge> = serde_json::from_value(case["edges"].clone()).unwrap();
        let expected: Vec<Edge> = serde_json::from_value(case["expected"].clone()).unwrap();
        for _ in 0..2 {
            assert_eq!(rollup(&edges, 6), expected, "{}", case["name"]);
            edges.reverse();
        }
        if let Some(epoch) = case["epoch"].as_i64() {
            let commits: Vec<Commit> = serde_json::from_value(case["commits"].clone()).unwrap();
            assert_eq!(
                rollup(&scores(&commits, epoch), 6),
                expected,
                "replay {}",
                case["name"]
            );
        }
    }
}
