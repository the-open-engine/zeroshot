use super::*;

#[test]
fn repository_source_aliases_require_one_identity_and_never_infer_a_checkout() {
    let run = json!({"source":{"repository":"Group/Subgroup/api"}});
    let selected = json!({"repoId":"forge:repository:1", "repoRoot":"/selected",
        "webUrl":"https://forge.example:443/Group/Subgroup/api.git/"});
    assert_eq!(
        source_root(&run, std::slice::from_ref(&selected)).as_deref(),
        Some("/selected")
    );
    assert_eq!(
        source_root(
            &json!({"source":{"repository":"api"}}),
            std::slice::from_ref(&selected)
        ),
        None
    );
    assert_eq!(
        source_root(
            &json!({"repoId":"forge:other", "source":run["source"]}),
            std::slice::from_ref(&selected)
        ),
        None
    );
    for other in [
        json!({"repoId":"forge:repository:2", "repoRoot":"/other", "webUrl":"https://other.example/Group/Subgroup/api"}),
        json!({"repoId":"forge:repository:2", "webUrl":"https://forge.example:8443/Group/Subgroup/api"}),
        json!({"repoId":"forge:repository:2", "webUrl":selected["webUrl"]}),
        json!({"repoId":selected["repoId"], "repoRoot":"/other", "webUrl":selected["webUrl"]}),
    ] {
        for entries in [[selected.clone(), other.clone()], [other, selected.clone()]] {
            assert_eq!(
                source_root(&run, &entries),
                None,
                "ambiguous repository source must not select a path"
            );
            let identified = json!({"repoId":"forge:repository:1", "source":run["source"]});
            assert_eq!(
                source_root(&identified, &entries).as_deref(),
                (entries[0]["repoId"] != entries[1]["repoId"]).then_some("/selected")
            );
        }
    }
    let remote = json!({"repoId":"forge:repository:1", "webUrl":selected["webUrl"]});
    assert_eq!(source_root(&run, &[remote]), None);
    let fork = json!({"repoId":"forge:repository:2", "repoRoot":"/fork", "webUrl":"https://forge.example/Fork/Subgroup/api"});
    assert_eq!(
        source_root(&run, &[selected, fork]).as_deref(),
        Some("/selected")
    );
}

#[test]
fn registered_skips_worktrees_inside_protected_user_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let repo = home.join("repos/main");
    let safe_wt = home.join("repos/wt-safe");
    let docs_wt = home.join("Documents/Codex/wt-hidden");
    let lib_wt = home.join("Library/Application Support/app/wt-lib");

    for dir in [&repo, &safe_wt, &docs_wt, &lib_wt] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::create_dir_all(repo.join(".git/worktrees/safe")).unwrap();
    fs::create_dir_all(repo.join(".git/worktrees/docs")).unwrap();
    fs::create_dir_all(repo.join(".git/worktrees/lib")).unwrap();
    fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(repo.join(".git/config"), "").unwrap();
    fs::write(
        repo.join(".git/worktrees/safe/gitdir"),
        format!("{}\n", safe_wt.join(".git").display()),
    )
    .unwrap();
    fs::write(
        repo.join(".git/worktrees/docs/gitdir"),
        format!("{}\n", docs_wt.join(".git").display()),
    )
    .unwrap();
    fs::write(
        repo.join(".git/worktrees/lib/gitdir"),
        format!("{}\n", lib_wt.join(".git").display()),
    )
    .unwrap();

    let paths = registered_for_home(repo.to_str().unwrap(), &home);
    assert!(paths.contains(repo.to_str().unwrap()));
    assert!(paths.contains(safe_wt.to_str().unwrap()));
    assert!(!paths.contains(docs_wt.to_str().unwrap()));
    assert!(!paths.contains(lib_wt.to_str().unwrap()));
}
