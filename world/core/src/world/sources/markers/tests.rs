use super::*;
use std::fs;
fn factories() -> Vec<Value> {
    vec![json!({"factory":"demo", "repoId":"git:demo", "repoRoot":"/checkout/demo"})]
}
fn line(id: &str, repo: &str) -> Value {
    json!({"id":id,"kind":"deploy","repo":repo,"at":"2026-12-11T10:00:00Z"})
}
fn snapshot(store: &Markers) -> Value {
    let mut data = json!({});
    store.apply(&mut data);
    data
}
fn empty_source() -> (tempfile::TempDir, std::path::PathBuf, Markers) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    (dir, path, Markers::default())
}
#[test]
fn validates_contract_and_resolves_ids_and_paths_without_discovery() {
    let f = factories();
    for repo in ["git:demo", "/checkout/demo", "/checkout/demo/"] {
        let mut m = parse(line("a", repo).to_string().as_bytes()).unwrap();
        assert!(resolve(&mut m, &f));
        assert_eq!(m.repo_id, "git:demo");
        assert_eq!(m.severity, super::MarkerSeverity::Info);
    }
    let mut m = parse(line("a", "unknown").to_string().as_bytes()).unwrap();
    assert!(!resolve(&mut m, &f));
    for (key, value) in [
        ("id", json!("")),
        ("at", json!("yesterday")),
        ("until", json!("2025-01-01T00:00:00Z")),
        ("path", json!("../escape")),
        ("severity", json!("critical")),
        ("url", json!("javascript:alert(1)")),
    ] {
        let mut v = line("a", "git:demo");
        v[key] = value;
        assert!(parse(v.to_string().as_bytes()).is_none(), "{key}");
    }
    for key in ["id", "repo", "kind", "at"] {
        let mut v = line("a", "git:demo");
        v.as_object_mut().unwrap().remove(key);
        assert!(parse(v.to_string().as_bytes()).is_none());
    }
}
#[test]
fn changed_files_replace_ids_and_deletion_removes_markers() {
    let (dir, path, mut store) = empty_source();
    fs::write(&path, format!("{}\n", line("a", "git:demo"))).unwrap();
    assert!(store.sample(dir.path(), &factories()));
    assert!(!store.sample(dir.path(), &factories()));
    let mut replacement = line("a", "git:demo");
    replacement["label"] = json!("replaced");
    fs::write(
        &path,
        format!(
            "{}\n{}\n{}\n",
            line("a", "git:demo"),
            replacement,
            line("b", "/checkout/demo")
        ),
    )
    .unwrap();
    assert!(store.sample(dir.path(), &factories()));
    let data = snapshot(&store);
    assert_eq!(data["markers"].as_array().unwrap().len(), 2);
    assert_eq!(data["markers"][0]["label"], "replaced");
    assert_eq!(data["markers"][0]["source"], path.to_str().unwrap());
    fs::remove_file(path).unwrap();
    assert!(store.sample(dir.path(), &factories()));
    assert_eq!(snapshot(&store)["markers"], json!([]));
}
#[test]
fn bounds_lines_and_caps_newest_per_repository_and_counts_bad_producers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let mut lines = vec![
        "{bad".into(),
        "x".repeat(MAX_LINE * 4),
        line("unknown", "unknown").to_string(),
    ];
    for i in 0..510 {
        let mut m = line(&format!("m{i:04}"), "git:demo");
        m["at"] = json!(format!("2026-12-11T10:{:02}:{:02}Z", i / 60, i % 60));
        lines.push(m.to_string());
    }
    lines.push(line("old-but-appended-last", "git:demo").to_string());
    fs::write(path, lines.join("\n")).unwrap();
    let mut store = Markers::default();
    store.sample(dir.path(), &factories());
    let data = snapshot(&store);
    assert_eq!(data["markers"].as_array().unwrap().len(), 500);
    assert_eq!(
        data["markerDiagnostics"],
        json!({"skipped":13,"unmatched":1})
    );
    assert_eq!(data["markers"][0]["id"], "m0010");
    let second = json!({"factory":"other","repoId":"unknown"});
    let mut f = factories();
    f.push(second);
    store.sample(dir.path(), &f);
    assert_eq!(snapshot(&store)["markerDiagnostics"]["unmatched"], 0);
}
#[test]
fn pushed_markers_replace_and_survive_file_deletion() {
    let (dir, path, mut store) = empty_source();
    fs::write(&path, line("a", "git:demo").to_string()).unwrap();
    store.sample(dir.path(), &factories());
    let mut pushed = line("a", "git:demo");
    pushed["label"] = json!("push");
    store
        .push(pushed.to_string().as_bytes(), &factories())
        .unwrap();
    assert_eq!(snapshot(&store)["markers"][0]["label"], "push");
    fs::remove_file(path).unwrap();
    store.sample(dir.path(), &factories());
    assert_eq!(snapshot(&store)["markers"].as_array().unwrap().len(), 1);
    assert!(
        store
            .push(line("a", "unknown").to_string().as_bytes(), &factories())
            .is_err()
    );
}

#[test]
fn unrelated_append_preserves_post_replacement_and_paths_resolve_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let original = line("a", "git:demo");
    fs::write(&path, format!("{original}\n")).unwrap();
    let mut store = Markers::default();
    store.sample(dir.path(), &factories());
    let mut push = original.clone();
    push["label"] = json!("pushed");
    store
        .push(push.to_string().as_bytes(), &factories())
        .unwrap();
    fs::write(&path, format!("{original}\n{}\n", line("b", "git:demo"))).unwrap();
    store.sample(dir.path(), &factories());
    assert_eq!(snapshot(&store)["markers"][0]["label"], "pushed");
    // Repeating the original bytes is a new definition even though its value is unchanged.
    use std::io::Write;
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file, "{original}").unwrap();
    assert!(store.sample(dir.path(), &factories()));
    let reasserted = snapshot(&store);
    assert_eq!(reasserted["markers"][0]["label"], Value::Null);
    assert_eq!(reasserted["markers"][0]["source"], path.to_str().unwrap());
    assert!(reasserted["markers"][0].get("fileLine").is_none());
    assert!(!store.sample(dir.path(), &factories()));
    let mut changed = original.clone();
    changed["label"] = json!("changed");
    fs::write(&path, format!("{changed}\n")).unwrap();
    store.sample(dir.path(), &factories());
    assert_eq!(snapshot(&store)["markers"][0]["label"], "changed");
    #[cfg(unix)]
    {
        let checkout = dir.path().join("checkout");
        fs::create_dir(&checkout).unwrap();
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&checkout, &alias).unwrap();
        let known = vec![
            json!({"factory":"alias", "repoId":"alias-id", "repoRoot":checkout.canonicalize().unwrap()}),
        ];
        let mut marker = parse(
            line("alias", alias.to_str().unwrap())
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        assert!(resolve(&mut marker, &known));
        assert_eq!(marker.repo_id, "alias-id");
    }
}
