use crate::git_fixture as fixture;
use fixture::{git, stage, write};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::tempdir;
use zeroshot_world_core::repo::{
    self,
    relations::{SAMPLE_FILES, normalize_slug},
};

#[test]
fn repository_identity_references_include_managed_repositories_and_reject_ambiguous_slugs() {
    use repo::relations::{RelationDetector, RepoDescriptor, Signals};
    struct References;
    impl RelationDetector for References {
        fn kind(&self) -> &'static str {
            "reference"
        }
        fn scan(&self, repo: &RepoDescriptor, _: &[String]) -> Signals {
            if repo.name == "consumer" {
                [
                    ("org/shared".into(), vec!["README.md".into()]),
                    ("org/unique".into(), vec!["README.md".into()]),
                ]
                .into()
            } else {
                Signals::new()
            }
        }
    }
    let dir = tempdir().unwrap();
    let consumer = init(
        dir.path(),
        "consumer",
        "https://one.example/org/consumer",
        &[("README.md", "fixture")],
    );
    let shared = init(
        dir.path(),
        "shared",
        "https://one.example/org/shared",
        &[("README.md", "fixture")],
    );
    let unique = init(
        dir.path(),
        "unique",
        "https://one.example/org/unique",
        &[("README.md", "fixture")],
    );
    let mut managed = entry(&consumer);
    managed["targets"] = json!(["eligible"]);
    let mut entries = vec![managed, entry(&shared), entry(&unique)];
    assert_eq!(repo::relations::discover(&entries, &[&References]).len(), 2);
    let collision = init(
        dir.path(),
        "other-shared",
        "https://two.example/org/shared",
        &[("README.md", "fixture")],
    );
    entries.push(entry(&collision));
    for entries in [entries.clone(), entries.into_iter().rev().collect()] {
        let relations = repo::relations::discover(&entries, &[&References]);
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0]["to"], "unique");
        assert_eq!(relations[0]["toRepoId"], "one.example/org/unique");
    }
}

fn commit(dir: &Path) {
    git(dir, &["commit", "-qm", "fixture"]);
}

fn init(root: &Path, name: &str, url: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir(&dir).unwrap();
    git(&dir, &["init", "-qb", "main"]);
    if !url.is_empty() {
        git(&dir, &["remote", "add", "origin", url]);
    }
    for (file, text) in files {
        stage(&dir, file, text);
    }
    commit(&dir);
    dir
}

fn entry(path: &Path) -> Value {
    json!({"factory":path.file_name().unwrap().to_str().unwrap(),"repoRoot":repo::repo_root(path).unwrap()})
}

fn pair<'a>(rows: &'a [Value], from: &str, to: &str) -> &'a Value {
    rows.iter()
        .find(|r| r["from"] == from && r["to"] == to)
        .unwrap()
}

#[test]
fn common_urls_and_relative_submodule_slugs() {
    for url in [
        "https://github.com/Acme/Core.git",
        "git@github.com:Acme/Core.git",
        "git://github.com/Acme/Core/",
    ] {
        assert_eq!(normalize_slug(url, None).as_deref(), Some("acme/core"));
    }
    assert_eq!(
        normalize_slug("ssh://git@gitlab.com/Group/Sub/App.git", None).as_deref(),
        Some("group/sub/app")
    );
    assert_eq!(
        normalize_slug("../opcore.git", Some("acme/app")).as_deref(),
        Some("acme/opcore")
    );
    for url in [
        "/Users/dev/repos/local-only",
        "file:///tmp/local-only",
        "not a url",
        "../core.git",
    ] {
        assert_eq!(normalize_slug(url, None), None);
    }
}

fn reference_repos(root: &Path) -> (Vec<Value>, PathBuf) {
    let core = init(
        root,
        "core",
        "git@github.com:acme/core.git",
        &[(
            "docs/cloud.md",
            "See https://github.com/acme/cloud for hosted runs.\n",
        )],
    );
    let utils = init(
        root,
        "core-utils",
        "https://github.com/acme/core-utils.git",
        &[("README.md", "Standalone helper acme/core-utils.\n")],
    );
    let cloud = init(
        root,
        "cloud",
        "https://github.com/acme/cloud.git",
        &[("notes/utils.md", "Mentions acme/core-utils only.\n")],
    );
    for i in 0..15 {
        stage(
            &cloud,
            &format!("pkg/f{i}.txt"),
            "uses https://github.com/acme/core\n",
        );
    }
    commit(&cloud);
    let modules = "[submodule \"vendor/core\"]\n\tpath = vendor/core\n\turl = ../core.git\n";
    let app = init(
        root,
        "app",
        "https://github.com/acme/app.git",
        &[(".gitmodules", modules)],
    );
    write(
        &app,
        ".gitmodules",
        format!(
            "{modules}[submodule \"vendor/cloud\"]\n\tpath = vendor/cloud\n\turl = ../cloud.git\n"
        ),
    );
    let solo = init(
        root,
        "solo",
        "git@github.com:other/solo.git",
        &[("src/a.py", "x = 1\n")],
    );
    let local = init(root, "local-only", "", &[("README.md", "acme/core\n")]);
    let entries = [&core, &utils, &cloud, &app, &solo, &local]
        .into_iter()
        .map(|p| entry(p))
        .collect();
    (entries, solo)
}

#[test]
fn submodules_grades_boundaries_and_cache_invalidation() {
    let root = tempdir().unwrap();
    let (mut entries, solo) = reference_repos(root.path());
    // A repeated settlement adds no rows, and a failed one is skipped.
    entries.push(entries[2].clone());
    entries.push(json!({"factory":"bad","error":"broken","repoRoot":"/bad"}));
    let rows = repo::discover_relations(&entries);
    assert_eq!(rows.len(), 3);
    let sub = pair(&rows, "app", "core");
    assert_eq!(sub["kind"], "submodule");
    assert_eq!(sub["grade"], 3);
    assert_eq!(sub["submodule"], true);
    assert_eq!(sub["submodulePaths"], json!(["vendor/core"]));
    let highway = pair(&rows, "cloud", "core");
    assert_eq!(highway["kind"], "reference");
    assert_eq!(highway["grade"], 2);
    assert_eq!(highway["mutual"], true);
    assert_eq!(highway["forward"]["count"], 15);
    assert_eq!(
        highway["reverse"],
        json!({"count":1,"files":["docs/cloud.md"]})
    );
    assert_eq!(
        highway["forward"]["files"].as_array().unwrap().len(),
        SAMPLE_FILES
    );
    assert_eq!(
        *pair(&rows, "cloud", "core-utils"),
        json!({
            "from":"cloud","to":"core-utils","fromRepoId":"github.com/acme/cloud","toRepoId":"github.com/acme/core-utils",
            "fromSlug":"acme/cloud","toSlug":"acme/core-utils","kind":"reference",
            "grade":0,"submodule":false,"submodulePaths":[],"weight":1,"mutual":false,
            "forward":{"count":1,"files":["notes/utils.md"]},"reverse":{"count":0,"files":[]}
        })
    );
    for i in 0..4 {
        stage(&solo, &format!("docs/r{i}.md"), "linked to acme/core\n");
    }
    commit(&solo);
    let updated = repo::discover_relations(&entries);
    let trade = pair(&updated, "solo", "core");
    assert_eq!(trade["grade"], 1);
    assert_eq!(trade["weight"], 4);
}

fn local_clone(root: &Path, source: &str, name: &str) -> PathBuf {
    git(root, &["clone", "-q", source, name]);
    root.join(name)
}

#[test]
fn settlement_and_relations_read_fetched_default_branch_over_stale_checkout() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    init(root, "remote-a", "", &[("src/a.py", "x = 1\n")]);
    let remote = init(root, "remote-b", "", &[("src/b.py", "y = 1\n")]);
    let a = local_clone(root, "remote-a", "alpha");
    let b = local_clone(root, "remote-b", "beta");
    stage(&remote, "src/new.py", "a = 1\nb = 2\nc = 3\n");
    stage(
        &remote,
        "docs/link.md",
        "Connected to https://github.com/acme/alpha\n",
    );
    commit(&remote);
    git(&b, &["fetch", "-q", "origin"]);
    for (dir, name) in [(&a, "alpha"), (&b, "beta")] {
        git(
            dir,
            &[
                "remote",
                "set-url",
                "origin",
                &format!("https://github.com/acme/{name}.git"),
            ],
        );
    }
    let settlement = repo::repo_settlement(b.to_str().unwrap()).unwrap();
    assert_eq!(settlement["ref"], "origin/main");
    assert_eq!(settlement["totalCommits"], 2);
    assert_eq!(settlement["totalLoc"], 4);
    assert!(!b.join("src/new.py").exists());
    let rows = repo::discover_relations(&[entry(&a), entry(&b)]);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        pair(&rows, "beta", "alpha")["forward"]["files"],
        json!(["docs/link.md"])
    );
}
