//! Homebrew installs its tools inside a Git checkout. Resolve the installed brew
//! launcher so a reference to one of those tools cannot discover a project.
use crate::host;
use std::{
    collections::BTreeSet,
    env,
    path::{Path, PathBuf},
    sync::LazyLock,
};

static INSTALLATIONS: LazyLock<BTreeSet<PathBuf>> = LazyLock::new(|| {
    let search = env::var_os("PATH").unwrap_or_default();
    let prefixes = ["HOMEBREW_REPOSITORY", "HOMEBREW_PREFIX"]
        .into_iter()
        .filter_map(env::var_os)
        .map(PathBuf::from);
    // Login services may have neither Homebrew's environment nor its bin directory on PATH.
    let defaults = ["/opt/homebrew", "/usr/local", "/home/linuxbrew/.linuxbrew"].map(PathBuf::from);
    env::split_paths(&search)
        .chain(prefixes.chain(defaults).map(|prefix| prefix.join("bin")))
        .filter(|dir| dir.is_absolute() && !host::is_protected_user_path(dir))
        .filter_map(|dir| dir.join("brew").canonicalize().ok())
        .filter(|brew| brew.ends_with("bin/brew"))
        .filter_map(|brew| {
            let root = brew.parent()?.parent()?;
            (!host::is_protected_user_path(root) && root.join("Library/Homebrew/brew.sh").is_file())
                .then(|| root.to_owned())
        })
        .collect()
});

pub(crate) fn is_installation(root: &Path) -> bool {
    INSTALLATIONS.contains(root)
}
