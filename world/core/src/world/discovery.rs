//! Cheap launch targets. Agent history is discovered later by the background snapshot worker.
use std::path::Path;

use crate::{host, repo};

/// A checkout selects its root. Outside a checkout, a workspace selects immediate
/// Git children only, never a recursive scan of the user's home or filesystem.
pub(super) fn local_targets(cwd: &Path) -> Vec<String> {
    let mut targets = local_targets_for_home(cwd, &host::home_dir());
    targets.retain(|root| !repo::homebrew::is_installation(Path::new(root)));
    targets
}

fn local_targets_for_home(cwd: &Path, home: &Path) -> Vec<String> {
    if cwd.parent().is_none()
        || host::same_lexical_path(cwd, home)
        || host::is_protected_under_home(cwd, home)
    {
        return Vec::new();
    }
    if let Some(root) = repo::repo_root(cwd) {
        return vec![root];
    }
    let mut children: Vec<_> = cwd
        .read_dir()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| !host::is_protected_under_home(p, home))
        .filter(|p| p.join(".git").exists())
        .collect();
    children.sort();
    children
        .iter()
        .filter_map(|path| repo::repo_root(path))
        .collect()
}

/// Promote only the activity-selected timeline, sharing recency with trace history.
pub(super) fn run_repos(
    timeline: &mut [super::schema::Expedition],
    entries: &mut Vec<super::schema::Factory>,
) {
    for run in timeline {
        if run.attached_to.is_none()
            && let Some(root) = run
                .canonical_repo_root
                .as_deref()
                .or(run.repo_root.as_deref())
                .filter(|r| !crate::agents::is_internal_data_path(r))
        {
            let root = run
                .checkout_root
                .as_ref()
                .and_then(|r| r.as_deref())
                .unwrap_or(root);
            run.attached_to = Some(super::entries::ensure_repo_entry(entries, root));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::local_targets_for_home;
    use std::{fs, path::Path};

    fn fake_git(dir: &Path) {
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(dir.join(".git/config"), "").unwrap();
    }

    #[test]
    fn local_targets_skips_home_root_and_protected_user_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        fake_git(&home.join("Documents/secret"));
        fake_git(&home.join("Desktop/deck"));
        fake_git(&home.join("Downloads/demo"));
        fake_git(&home.join("direct-in-home"));
        fake_git(&home.join("repos/visible"));

        assert!(local_targets_for_home(&home, &home).is_empty());
        assert!(local_targets_for_home(Path::new("/"), &home).is_empty());
        assert!(local_targets_for_home(&home.join("Documents"), &home).is_empty());
        assert!(local_targets_for_home(&home.join("Documents/secret"), &home).is_empty());

        let found = local_targets_for_home(&home.join("repos"), &home);
        assert_eq!(
            found,
            vec![home.join("repos/visible").to_string_lossy().into_owned()]
        );
    }
}
