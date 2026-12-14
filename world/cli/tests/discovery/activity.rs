use super::*;

fn claude_session(f: &Fixture, root: &Path, id: &str, at: &str) {
    let project = zeroshot_world_core::agents::project_dir(root.to_str().unwrap());
    write(
        &f.home
            .join(format!(".claude/projects/{project}/{id}.jsonl")),
        json!({"type":"user", "cwd":root, "timestamp":at, "message":{"content":"Code"}}),
    );
}

#[test]
fn recent_activity_survives_timeline_limit_and_hydration() {
    let f = Fixture::new();
    let busy = repo(&f.root, "busy");
    let quiet = repo(&f.root, "quiet");
    let now = time::OffsetDateTime::now_utc();
    let newer = host::fmt_iso_secs(now - time::Duration::hours(1));
    let older = host::fmt_iso_secs(now - time::Duration::days(1));
    // Fill the replay timeline exactly: 1,100 sessions of one harness and 100 of another.
    for i in 0..1100 {
        claude_session(&f, &busy, &format!("busy-{i}"), &newer);
    }
    for i in 0..100 {
        write(
            &f.home.join(format!(".pi/agent/sessions/busy/{i}.jsonl")),
            json!({"type":"session", "cwd":busy, "timestamp":newer}),
        );
    }
    claude_session(&f, &quiet, "quiet", &older);
    // A still older observation must not replace the latest activity summary.
    claude_session(
        &f,
        &quiet,
        "older",
        &host::fmt_iso_secs(now - time::Duration::days(10)),
    );
    let data = f.snapshot(&[]);
    assert_eq!(
        data["externalAgentTimeline"].as_array().unwrap().len(),
        1200
    );
    assert!(
        data["externalAgentTimeline"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["attachedTo"] == "busy")
    );
    for (root, at) in [(&busy, &newer), (&quiet, &older)] {
        let entry = data["factories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["repoRoot"] == root.to_str().unwrap())
            .unwrap();
        assert_eq!(entry["lastAgentActivityAt"], *at);
    }
    let scoped = f.snapshot(&[quiet.to_str().unwrap()]);
    assert_eq!(scoped["factories"].as_array().unwrap().len(), 1);
    assert_eq!(scoped["factories"][0]["lastAgentActivityAt"], older);
    let server = f.server(&[]);
    let live = server.until(|s| s.get("hydrating").is_none() && contains(s, &quiet));
    let entry = live["factories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["repoRoot"] == quiet.to_str().unwrap())
        .unwrap();
    assert_eq!(entry["lastAgentActivityAt"], older);
}
