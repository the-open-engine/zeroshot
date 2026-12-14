use super::*;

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
