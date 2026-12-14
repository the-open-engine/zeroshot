//! The saved map is a public snapshot too, including caches written by older producers.
use super::*;

fn wait<T>(mut read: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(Instant::now() < deadline, "startup preview timeout");
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct ResumeDiscovery(PathBuf);
impl Drop for ResumeDiscovery {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn committed_fixture() -> Fixture {
    let f = Fixture::new();
    fs::create_dir(f.cwd.join("src")).unwrap();
    fs::write(f.cwd.join("src/main.rs"), "fn main() {}\n").unwrap();
    for args in [
        vec!["git", "add", "."],
        vec![
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "offline startup",
        ],
    ] {
        assert!(
            host::default_host()
                .run(&host::run_strings(&args), Some(&f.cwd), 10, None)
                .ok()
        );
    }
    f
}

#[test]
fn saved_and_embedded_restart_previews_follow_the_snapshot_contract() {
    let f = committed_fixture();
    let server = f.server(&["."]);
    server.until(|s| s.get("loading").is_none() && s.get("hydrating").is_none());
    let cache = wait(|| {
        fs::read_dir(f.home.join(".cache/zeroshot-world"))
            .ok()?
            .flatten()
            .find(|e| {
                e.file_name().to_string_lossy().starts_with("last-map-")
                    && e.path().extension().is_some_and(|ext| ext == "json")
            })
            .map(|e| e.path())
    });
    let saved: Value = serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
    schema::validate(&saved);
    assert_eq!(saved["cached"], true);
    let commit = &saved["factories"][0]["folders"][0]["recentCommits"][0];
    assert!(
        commit["author"].is_string(),
        "recent commit must cross the typed boundary: {commit}"
    );
    drop(server);

    // An existing cache can predate the typed wire contract. Keep additive data during migration.
    let mut legacy = saved;
    legacy["factories"][0]["githubUrl"] = Value::Null;
    legacy["factories"][0]["folders"][0]["recentCommits"][0]
        .as_object_mut()
        .unwrap()
        .remove("author");
    legacy["factories"][0]["future"] = json!({"keep":true});
    write(&cache, legacy);
    let pause = f.home.join("pause-discovery");
    fs::write(&pause, "").unwrap();
    let git = f.home.join("bin/git");
    fs::write(&git, "#!/bin/sh\nwhile [ -e \"$HOME/pause-discovery\" ]; do /bin/sleep 0.02; done\nexec /usr/bin/git \"$@\"\n").unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    let server = f.server(&["."]);
    let resume = ResumeDiscovery(pause);
    let preview: Value = wait(|| {
        let (status, html) = server.request_text("GET", "/", json!(null));
        assert_eq!(status, 200);
        let json = html
            .split("id=\"world-bootstrap\">")
            .nth(1)?
            .split("</script>")
            .next()?;
        serde_json::from_str(json).ok()
    });
    schema::validate(&preview);
    assert_eq!(preview["cached"], true);
    assert_eq!(preview["factories"][0]["future"]["keep"], true);
    assert!(preview["factories"][0].get("githubUrl").is_none());
    drop(resume);
    let live = server.until(|s| s.get("loading").is_none() && s.get("hydrating").is_none());
    schema::validate(&live);
    assert_eq!(
        preview["factories"][0]["repoId"],
        live["factories"][0]["repoId"]
    );
}
