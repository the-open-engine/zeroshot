//! `render` checks for Chrome before it clones or scans anything.
use std::process::Command;

#[test]
fn render_fails_on_missing_chrome_before_cloning() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("no-chrome");
    let out = Command::new(env!("CARGO_BIN_EXE_zeroshot-world"))
        .args(["render", "https://127.0.0.1:9/never-cloned.git", "-o"])
        .arg(dir.path().join("out.mp4"))
        .env("CHROME_BIN", &missing)
        .env("HOME", dir.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "render should fail: {stderr}");
    assert!(
        stderr.contains("CHROME_BIN"),
        "expected Chrome error: {stderr}"
    );
    assert!(
        !stderr.contains("cloning"),
        "cloned before checking Chrome: {stderr}"
    );
}
