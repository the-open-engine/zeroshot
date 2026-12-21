use super::fixture;
use std::collections::BTreeSet;
use zeroshot_world_core::repo::{checkouts, git_tools};

#[test]
fn bare_common_directory_is_authoritative_even_when_named_dot_git() {
    for name in ["shared.git", ".git"] {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let seed = base.join("seed");
        std::fs::create_dir(&seed).unwrap();
        fixture::git(&seed, &["init", "-qb", "main"]);
        fixture::stage(&seed, "src/a.rs", "fn main() {}\n");
        fixture::git(&seed, &["commit", "-qm", "base"]);
        let common = base.join(name);
        fixture::git(&seed, &["clone", "--bare", ".", common.to_str().unwrap()]);
        fixture::git(
            &common,
            &[
                "remote",
                "set-url",
                "origin",
                "git@github.com:example/bare.git",
            ],
        );
        let first = base.join("main");
        let second = base.join("feature");
        fixture::git(&common, &["worktree", "add", "../main", "main"]);
        fixture::git(
            &common,
            &["worktree", "add", "-b", "feature/topic", "../feature"],
        );
        // Git can store both checkout pointers and registration back-pointers relatively.
        fixture::write(
            &second,
            ".git",
            format!("gitdir: ../{name}/worktrees/feature\n"),
        );
        fixture::write(
            &common,
            "worktrees/feature/gitdir",
            "../../../feature/.git\n",
        );
        let expected: BTreeSet<_> = [&first, &second]
            .map(|p| p.to_str().unwrap().to_owned())
            .into();
        for root in [&common, &first, &second] {
            let info = git_tools::git_info(root).unwrap();
            assert_eq!(info.common_dir, common);
            assert_eq!(info.canonical_root, common.to_str().unwrap());
            assert_eq!(info.is_worktree(), root != &common);
            assert_eq!(checkouts::registered(root.to_str().unwrap()), expected);
            assert_eq!(
                git_tools::web_url(root.to_str().unwrap()).as_deref(),
                Some("https://github.com/example/bare")
            );
        }
        assert!(
            checkouts::sample(common.to_str().unwrap()).is_none(),
            "a bare Git directory is not a checkout"
        );
        assert_eq!(
            git_tools::git_info(&second.join("src/a.rs"))
                .unwrap()
                .branch
                .as_deref(),
            Some("feature/topic")
        );
    }
}

#[test]
fn separate_git_directory_preserves_primary_and_linked_checkout_identity() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let primary = base.join("primary");
    let linked = base.join("linked");
    let common = base.join("storage");
    std::fs::create_dir(&primary).unwrap();
    fixture::git(
        &primary,
        &[
            "init",
            "-qb",
            "main",
            "--separate-git-dir",
            common.to_str().unwrap(),
        ],
    );
    fixture::stage(&primary, "src/a.rs", "fn main() {}\n");
    fixture::git(&primary, &["commit", "-qm", "base"]);
    fixture::git(&primary, &["worktree", "add", "-b", "topic", "../linked"]);
    for root in [&primary, &linked, &common] {
        let info = git_tools::git_info(root).unwrap();
        assert_eq!(info.canonical_root, common.to_str().unwrap());
        assert_eq!(info.is_worktree(), root == &linked);
        assert_eq!(info.has_checkout, root != &common);
        assert!(checkouts::registered(root.to_str().unwrap()).contains(linked.to_str().unwrap()));
    }
    assert!(checkouts::registered(primary.to_str().unwrap()).contains(primary.to_str().unwrap()));
}

#[test]
fn repository_web_urls_support_forges_and_strip_transport_secrets() {
    let temp = tempfile::tempdir().unwrap();
    fixture::git(temp.path(), &["init", "-qb", "main"]);
    fixture::git(
        temp.path(),
        &["remote", "add", "origin", "https://github.com/Org/Repo.git"],
    );
    for (remote, expected) in [
        (
            "https://github.com/Org/Repo.git",
            Some("https://github.com/Org/Repo"),
        ),
        (
            "git@gitlab.com:Group/Subgroup/Repo.git",
            Some("https://gitlab.com/Group/Subgroup/Repo"),
        ),
        (
            "ssh://git@bitbucket.org:22/Team/Repo.git",
            Some("https://bitbucket.org/Team/Repo"),
        ),
        (
            "git@codeberg.org:Org/Repo.git",
            Some("https://codeberg.org/Org/Repo"),
        ),
        (
            "https://user:secret@forge.example:8443/Group/Repo.git/?token=secret#fragment",
            Some("https://forge.example:8443/Group/Repo"),
        ),
        (
            "git://forge.example/Group/Repo.git",
            Some("https://forge.example/Group/Repo"),
        ),
        (
            "http://forge.example/git/project.git",
            Some("http://forge.example/git/project"),
        ),
        ("/local/repo.git", None),
        ("file:///local/repo.git", None),
        ("https://forge.example/", None),
    ] {
        fixture::git(temp.path(), &["remote", "set-url", "origin", remote]);
        assert_eq!(
            git_tools::web_url(temp.path().to_str().unwrap()).as_deref(),
            expected,
            "{remote}"
        );
    }
}
