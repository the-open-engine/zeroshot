//! Local Git fixtures shared by the two repository integration suites.
use std::{fs, path::Path};
use zeroshot_world_core::host::{Host, default_host, run_strings};

pub(super) fn git(dir: &Path, args: &[&str]) {
    // Fixture commits include deliberately binary or generated sources. Keep them independent
    // of the developer's signing settings and machine-wide commit hooks.
    let mut cmd = run_strings(&[
        "git",
        "-c",
        "core.hooksPath=.git/fixture-hooks",
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.org",
        "-c",
        "commit.gpgsign=false",
    ]);
    cmd.extend(run_strings(args));
    let result = default_host().run(&cmd, Some(dir), 15, None);
    assert!(result.ok(), "{cmd:?}: {}", result.err);
}

pub(super) fn write(dir: &Path, path: &str, text: impl AsRef<[u8]>) {
    let file = dir.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

pub(super) fn stage(dir: &Path, path: &str, content: impl AsRef<[u8]>) {
    write(dir, path, content);
    git(dir, &["add", "--", path]);
}
