use crate::common as fixtures;
use fixtures::{NOW, agent, folder, repo, write};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::tempdir;
use time::OffsetDateTime;
use zeroshot_world_core::{
    agents::{HistoryOptions, history_with, project_dir},
    cache_io::iso_ms,
    feeds::FactoryBinding,
    host::{CmdResult, Host},
    traces::*,
};

fn id(ms: i64, num: u32) -> String {
    let hex = format!("{ms:012x}");
    format!("{}-{}-7000-8000-{num:012x}", &hex[..8], &hex[8..])
}
fn run(ms: i64, num: u32, title: &str, outcome: &str) -> Value {
    let rid = id(ms, num);
    json!({"runId":rid,"partId":rid,"atCursor":format!("c{num}"),"title":title,"status":{"phase":"finished","terminalResult":{"status":outcome}}})
}
fn config(_dir: &Path, name: &str, prefix: &str, lanes: Value) -> FactoryBinding {
    serde_json::from_value(json!({
        "name": name,
        "titlePrefix": prefix,
        "baseBranch": "main",
        "lanes": lanes,
    }))
    .unwrap()
}
#[derive(Default)]
struct Watch {
    rows: Vec<Value>,
    calls: AtomicUsize,
}
impl Host for Watch {
    fn run(&self, cmd: &[String], _: Option<&Path>, _: u64, _: Option<&str>) -> CmdResult {
        panic!("unexpected {cmd:?}")
    }
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(NOW).unwrap()
    }
    fn stream_lines(&self, cmd: &[String], timeout: u64, group: bool) -> Vec<String> {
        assert_eq!(&cmd[..2], ["zeroshot", "watch"]);
        assert_eq!(cmd[3], "--after");
        assert_eq!(cmd[4], format!("{}@v2:0", cmd[2]));
        assert!([750, 4000].contains(&timeout));
        assert!(!group);
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.rows.iter().map(Value::to_string).collect()
    }
}
fn event(t: i64, active: &[(&str, &str, i64)]) -> Value {
    let execs: Vec<_> = active
        .iter()
        .map(|(id, n, at)| json!({"execution":id,"node":n,"startedAt":at}))
        .collect();
    json!({"recordedAt":t,"status":{"activeExecutions":execs}})
}
#[test]
fn parallel_and_loop_steps_survive_disk_cache_reload() {
    let tmp = tempdir().unwrap();
    let t = NOW * 1000 - 600_000;
    let r = run(t, 101, "Demo inner #394", "succeeded");
    let w = Watch {
        rows: vec![
            event(t + 1000, &[("e1", "worker", t + 1000)]),
            event(
                t + 5000,
                &[
                    ("e2", "verify_gates", t + 5000),
                    ("e3", "review_rigor", t + 5000),
                ],
            ),
            event(t + 8000, &[("e2", "verify_gates", t + 5000)]),
            event(t + 10_000, &[("e4", "worker", t + 10_000)]),
            event(t + 14_000, &[]),
        ],
        ..Watch::default()
    };
    let rid = r["runId"].as_str().unwrap().to_owned();
    let traces = trace_runs(std::slice::from_ref(&r), &[], tmp.path(), &w);
    let trace = &traces[&rid];
    assert_eq!(trace["outcome"], "succeeded");
    assert_eq!(trace["endedMs"], t + 14_000);
    assert_eq!(
        trace["steps"],
        json!([
            ["worker", t + 1000, t + 5000],
            ["review_rigor", t + 5000, t + 8000],
            ["verify_gates", t + 5000, t + 10_000],
            ["worker", t + 10_000, t + 14_000]
        ])
    );
    let reload = tempdir().unwrap();
    fs::copy(
        tmp.path().join("run-traces.json"),
        reload.path().join("run-traces.json"),
    )
    .unwrap();
    assert_eq!(
        trace_runs(std::slice::from_ref(&r), &[], reload.path(), &w)[&rid],
        *trace
    );
    assert_eq!(w.calls.load(Ordering::Relaxed), 1);
    let mut updated = r;
    updated["atCursor"] = json!("new-cursor");
    trace_runs(&[updated], &[], tmp.path(), &w);
    assert_eq!(w.calls.load(Ordering::Relaxed), 2);
}
#[test]
fn active_runs_keep_open_steps_and_are_refreshed() {
    let tmp = tempdir().unwrap();
    let t = NOW * 1000;
    let r = json!({"runId":id(t,1),"status":{"phase":"running","activeExecutions":[{"node":"worker","startedAt":t}]}});
    let w = Watch::default();
    for _ in 0..2 {
        let res = trace_runs(std::slice::from_ref(&r), &[], tmp.path(), &w);
        assert_eq!(res[&id(t, 1)]["steps"], json!([["worker", t, null]]));
        assert_eq!(res[&id(t, 1)]["ended"], Value::Null);
    }
    assert_eq!(w.calls.load(Ordering::Relaxed), 2);
    assert!(!tmp.path().join("run-traces.json").exists());
}
#[test]
fn attaches_operations_factory_meta_and_expeditions() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let t = NOW * 1000;
    let runs = [
        run(t - 300_000, 201, "daily-digest-email / job 99", "succeeded"),
        run(t - 240_000, 202, "Demo factory batch 4 lane B", "succeeded"),
        run(t - 180_000, 203, "Demo meta (stall)", "failed"),
        run(t - 120_000, 204, "Demo experiment conclude", "succeeded"),
    ];
    let configs = [
        config(
            dir,
            "demo",
            "Demo factory",
            json!([{"name":"A","checkout":dir.join("a")},{"name":"B","checkout":dir.join("b")}]),
        ),
        config(
            dir,
            "demo-meta",
            "Demo meta",
            json!([{"name":"A","checkout":dir.join("m"),"workspace":true}]),
        ),
    ];
    let mut entries = [
        json!({"factory":"demo","kind":"factory","lanes":[],"folders":[{"name":"src"}],"ledgerTimeline":[],
        "operations":{"workflows":[{"name":"daily","jobs":[]},{"name":"daily-digest-email","jobs":[]}]}}),
        json!({"factory":"demo-meta","kind":"factory","lanes":[],"folders":[],"ledgerTimeline":[]}),
    ];
    assert!(attach_run_timelines(&mut entries, &configs, &[]).is_empty());
    let host = Watch {
        rows: vec![event(t - 60_000, &[])],
        ..Watch::default()
    };
    let result = attach_with(
        &mut entries,
        &configs,
        &runs,
        RunContext {
            host: &host,
            cache_dir: dir,
            repo_root: &|_| None,
        },
    );
    let groups = &entries[0]["operations"]["workflows"];
    assert_eq!(groups[0]["jobs"], json!([]));
    assert_eq!(groups[1]["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(groups[1]["jobs"][0]["runs"][0]["id"], runs[0]["runId"]);
    assert_eq!(entries[0]["runTimeline"].as_array().unwrap().len(), 1);
    assert_eq!(entries[0]["runTimeline"][0]["lane"], "B");
    assert_eq!(entries[1]["runTimeline"].as_array().unwrap().len(), 1);
    assert_eq!(entries[1]["runTimeline"][0]["outcome"], "failed");
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["run"], runs[3]["runId"]);
    assert_eq!(result[0]["attachedTo"], "demo");
}

#[test]
fn scoped_attach_skips_unlisted_runs_before_tracing() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let t = (NOW - 300) * 1000;
    let mut attached = run(t, 1, "Fix demo bug", "completed");
    attached["cwd"] = json!("/repos/demo");
    let mut unrelated = run(t + 1000, 2, "Unrelated experiment", "completed");
    unrelated["cwd"] = json!("/repos/elsewhere");
    let workflow = run(t + 2000, 3, "daily-digest-email: send", "completed");
    let runs = [attached, unrelated, workflow];
    let configs = [config(dir, "demo", "Demo factory", json!([]))];
    let mut entries = [json!({
        "factory": "demo",
        "kind": "factory",
        "repoRoot": "/repos/demo",
        "lanes": [],
        "folders": [],
        "ledgerTimeline": [],
        "operations": {"workflows": [{"name": "daily-digest-email", "jobs": []}]}
    })];
    let host = Watch {
        rows: vec![event(t - 60_000, &[])],
        ..Watch::default()
    };
    let result = attach_with_scope(
        &mut entries,
        &configs,
        &runs,
        RunContext {
            host: &host,
            cache_dir: dir,
            repo_root: &|p| (p == Path::new("/repos/demo")).then(|| "/repos/demo".into()),
        },
        false,
    );
    assert_eq!(host.calls.load(Ordering::SeqCst), 2);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["run"], runs[0]["runId"]);
    assert_eq!(
        entries[0]["operations"]["workflows"][0]["jobs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
#[test]
fn a_job_that_runs_all_the_time_leaves_room_for_other_runs() {
    let tmp = tempdir().unwrap();
    let t = (NOW - 300) * 1000;
    let mut runs: Vec<Value> = (0..600)
        .map(|n| run(t, n, &format!("send / mailer job {n}"), "completed"))
        .collect();
    let mut on_checkout = run(t, 600, "Fix demo bug", "completed");
    on_checkout["cwd"] = json!("/repos/demo");
    runs.push(on_checkout);
    let mut entries = [json!({
        "factory": "demo",
        "kind": "repo",
        "repoRoot": "/repos/demo",
        "lanes": [],
        "folders": [],
        "ledgerTimeline": [],
        "operations": {"workflows": [{"name": "mailer", "jobs": []}]}
    })];
    let host = Watch {
        rows: vec![event(t - 60_000, &[])],
        ..Watch::default()
    };
    let result = attach_with(
        &mut entries,
        &[],
        &runs,
        RunContext {
            host: &host,
            cache_dir: tmp.path(),
            repo_root: &|p| (p == Path::new("/repos/demo")).then(|| "/repos/demo".into()),
        },
    );
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["run"], runs[600]["runId"]);
    let jobs = entries[0]["operations"]["workflows"][0]["jobs"]
        .as_array()
        .unwrap();
    assert_eq!(jobs.len(), 499);
}
fn history_files(home: &Path, root: &Path) {
    let codex = home.join(".codex");
    fs::create_dir_all(&codex).unwrap();
    let sql=format!("CREATE TABLE threads (id TEXT,title TEXT,cwd TEXT,created_at INT,updated_at INT,model TEXT,rollout_path TEXT);
        INSERT INTO threads VALUES ('t-real-1234','Refactor replay timeline','{}',{},{},'gpt-5','');
        INSERT INTO threads VALUES ('t-zs-5678','Execute this graph node using the shared workspace.','{}',{},{},'gpt-5','');",
        root.display(),NOW-600,NOW-120,root.display(),NOW-300,NOW-60);
    fixtures::seed_threads(&codex, &sql);
    let log = home.join(
        ".gemini/antigravity-cli/brain/conv-abc12345/.system_generated/logs/transcript.jsonl",
    );
    // The generated conversation title names the chat, not its opening prompt.
    fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
    rusqlite::Connection::open(home.join(".gemini/antigravity-cli/conversation_summaries.db"))
        .unwrap()
        .execute_batch(
            "CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '');
             INSERT INTO conversation_summaries VALUES ('conv-abc12345', 'Replay timeline repair');",
        )
        .unwrap();
    let path = root.join("src/app.py");
    let stamp = |age| iso_ms(Some((NOW - age) * 1000));
    write(
        &log,
        &[
            json!({"created_at":stamp(1800),"type":"USER_INPUT","content":"Fix timeline replay"}),
            json!({"created_at":stamp(1740),"tool_calls":[{"arguments":{"Path":path}}]}),
            json!({"created_at":stamp(300),"tool_calls":[{"arguments":{"Path":path}}]}),
        ],
        NOW,
    );
    let dir = home
        .join(".claude/projects")
        .join(project_dir(root.to_str().unwrap()));
    let row =
        json!({"type":"user","cwd":root,"timestamp":stamp(900),"message":{"content":"Fix tests"}});
    write(
        &dir.join("old.jsonl"),
        std::slice::from_ref(&row),
        NOW - 31 * 86400,
    );
    let named = json!({"type":"ai-title","aiTitle":"Test suite repair"});
    write(&dir.join("current.jsonl"), &[row, named], NOW);
}
#[test]
fn history_merges_codex_antigravity_claude_and_live_observations() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let cache = tmp.path().join("cache");
    let root = repo(tmp.path(), "myrepo", None);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/app.py"), "x = 1\n").unwrap();
    history_files(&home, &root);
    let entries =
        [json!({"factory":"myrepo","kind":"repo","repoRoot":root,"folders":[{"name":"src"}]})];
    let live = [
        json!({"id":"pi:live1","harness":"pi","label":"pi","state":"working","title":"Live pi session","attachedTo":"myrepo",
        "folder":"src","cwd":root,"startedAt":iso_ms(Some((NOW-60)*1000))}),
    ];
    let config_dir = home.join(".config/zeroshot-world");
    let options = || HistoryOptions {
        home: &home,
        config_dir: &config_dir,
        cache_dir: &cache,
        now: NOW as f64,
        record_observations: true,
        match_folder: &folder,
    };
    let out = history_with(&entries, &[], &live, options());
    assert_eq!(out.len(), 4);
    assert_eq!(agent(&out, "codex:t-real-1234")["attachedTo"], "myrepo");
    assert_eq!(agent(&out, "claude:current")["title"], "Test suite repair");
    let agy = agent(&out, "antigravity:conv-abc12345");
    assert_eq!(agy["title"], "Replay timeline repair");
    assert_eq!(
        agy["spans"],
        json!([
            [(NOW - 1800) * 1000, (NOW - 1740) * 1000],
            [(NOW - 300) * 1000, (NOW - 300) * 1000 + 45_000]
        ])
    );
    assert_eq!(agy["folder"], "src");
    assert_eq!(agent(&out, "pi:live1")["live"], true);
    assert_eq!(agent(&out, "pi:live1")["endedAt"], Value::Null);
    let second = history_with(&entries, &[], &live, options());
    assert_eq!(out, second);
    assert_eq!(
        fs::read_to_string(cache.join("agent-observations.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert!(cache.join("agent-sessions.json").is_file());
    let replay = history_with(&entries, &[], &[], options());
    assert_eq!(agent(&replay, "pi:live1")["live"], false);
    assert_eq!(
        agent(&replay, "pi:live1")["endedAt"],
        json!(iso_ms(Some(NOW * 1000)))
    );
}

#[test]
fn a_replayed_session_keeps_where_in_its_repository_it_worked_each_half_hour() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let root = repo(tmp.path(), "myrepo", None);
    let other = repo(tmp.path(), "other", None);
    for (dir, file) in [
        (&root, "src/app.py"),
        (&root, "docs/guide.md"),
        (&root, "target/out/a.txt"),
        (&other, "lib/x.py"),
    ] {
        fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        fs::write(dir.join(file), "x\n").unwrap();
    }
    let at = |age: i64| (NOW - age) * 1000;
    let tool = |age: i64, input: Value| {
        json!({"type":"assistant","cwd":root,"timestamp":iso_ms(Some(at(age))),
            "message":{"content":[{"type":"tool_use","id":"t","name":"Bash","input":input}]}})
    };
    let dir = home
        .join(".claude/projects")
        .join(project_dir(root.to_str().unwrap()));
    write(
        &dir.join("session.jsonl"),
        &[
            json!({"type":"user","cwd":root,"timestamp":iso_ms(Some(at(7300))),"message":{"content":"Fix the guide"}}),
            tool(
                7200,
                json!({"command":"sed -n 1,20p src/app.py && ls src/*.py src/gone.py"}),
            ),
            tool(7190, json!({"file_path":root.join("src/app.py")})),
            tool(5400, json!({"command":"cat target/out/a.txt"})),
            tool(
                3600,
                json!({"command":format!("cat {}", other.join("lib/x.py").display())}),
            ),
            tool(300, json!({"file_path":root.join("docs/guide.md")})),
            tool(
                290,
                json!({"command":"cat target/out/a.txt; cat target/out/a.txt"}),
            ),
        ],
        NOW,
    );
    let entries = [
        json!({"factory":"myrepo","kind":"repo","repoRoot":root,"folders":[{"name":"src"},{"name":"docs"}]}),
    ];
    let out = history_with(
        &entries,
        &[],
        &[],
        HistoryOptions {
            home: &home,
            config_dir: &home.join(".config/zeroshot-world"),
            cache_dir: &tmp.path().join("cache"),
            now: NOW as f64,
            record_observations: false,
            match_folder: &folder,
        },
    );
    assert_eq!(
        agent(&out, "claude:session")["workTrail"],
        json!([[at(7200), "src"], [at(300), "docs"]]),
        "files named relative to where it ran count, patterns, missing files, other repositories and build output do not"
    );
}

#[test]
fn a_live_agent_and_the_transcript_of_its_session_are_one_record() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let root = repo(tmp.path(), "myrepo", None);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/app.py"), "x\n").unwrap();
    let session = "5e551011-aaaa-bbbb-cccc-000000000001";
    let at = |age: i64| iso_ms(Some((NOW - age) * 1000));
    let dir = home
        .join(".claude/projects")
        .join(project_dir(root.to_str().unwrap()));
    write(
        &dir.join(format!("{session}.jsonl")),
        &[
            json!({"type":"user","cwd":root,"timestamp":at(7200),"message":{"content":"Fix the app"}}),
            json!({"type":"assistant","cwd":root,"timestamp":at(7100),"message":{"content":[
                {"type":"tool_use","id":"t","name":"Edit","input":{"file_path":root.join("src/app.py")}}]}}),
        ],
        NOW,
    );
    let entries =
        [json!({"factory":"myrepo","kind":"repo","repoRoot":root,"folders":[{"name":"src"}]})];
    let live = [
        json!({"id":"claude:4242","harness":"claude","label":"claude","state":"working","sessionId":session,
        "attachedTo":"myrepo","cwd":root,"title":"Live session","startedAt":at(60)}),
    ];
    let out = history_with(
        &entries,
        &[],
        &live,
        HistoryOptions {
            home: &home,
            config_dir: &home.join(".config/zeroshot-world"),
            cache_dir: &tmp.path().join("cache"),
            now: NOW as f64,
            record_observations: false,
            match_folder: &folder,
        },
    );
    assert_eq!(out.len(), 1, "one agent, not a live one and a replayed one");
    let agent = agent(&out, "claude:4242");
    assert_eq!(
        agent["startedAt"],
        json!(at(7200)),
        "it has the session's history"
    );
    assert_eq!(agent["workTrail"][0][1], "src");
    assert_eq!(agent["live"], true);
}

#[test]
fn completed_run_recency_uses_watch_activity_and_changed_cursors() {
    let tmp = tempdir().unwrap();
    let now = NOW * 1000;
    let cutoff = now - 30 * 86_400_000;
    let mut r = run(cutoff - 86_400_000, 91, "Long running work", "succeeded");
    let expired = Watch {
        rows: vec![event(cutoff - 1, &[])],
        ..Watch::default()
    };
    assert!(trace_runs(std::slice::from_ref(&r), &[], tmp.path(), &expired).is_empty());
    assert!(trace_runs(std::slice::from_ref(&r), &[], tmp.path(), &expired).is_empty());
    assert_eq!(expired.calls.load(Ordering::Relaxed), 1);
    r["atCursor"] = json!("resumed-terminal");
    let boundary = Watch {
        rows: vec![event(cutoff, &[])],
        ..Watch::default()
    };
    let traces = trace_runs(std::slice::from_ref(&r), &[], tmp.path(), &boundary);
    assert_eq!(traces[r["runId"].as_str().unwrap()]["endedMs"], cutoff);
    assert_eq!(boundary.calls.load(Ordering::Relaxed), 1);
    assert_eq!(trace_runs(&[r], &[], tmp.path(), &boundary), traces);
    assert_eq!(boundary.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn recorded_appearance_survives_catalog_changes_and_removal() {
    use zeroshot_world_core::agents::{harnesses::Registry, record_live_observations};
    let tmp = tempdir().unwrap();
    let root = repo(tmp.path(), "myrepo", None);
    let config = tmp.path().join("config");
    fs::create_dir_all(&config).unwrap();
    let descriptor = include_str!("../../../web/tests/fixtures/harnesses/demo.toml");
    fs::write(config.join("demo.toml"), descriptor).unwrap();
    let registry = Registry::load(&config);
    let mut row = json!({"id":"demo-agent:501","state":"working","cwd":root,"repoRoot":root,"attachedTo":"myrepo"});
    registry.get("demo-agent").unwrap().decorate(&mut row);
    let pink = row["harnessStyle"].clone();
    let cache = tmp.path().join("cache");
    record_live_observations(&[row.clone()], &cache, (NOW - 60) as f64);
    row["harnessStyle"]["color"] = json!("#00ff00");
    let green = row["harnessStyle"].clone();
    record_live_observations(&[row.clone()], &cache, (NOW - 30) as f64);
    record_live_observations(&[row], &cache, (NOW - 20) as f64);
    assert_eq!(
        fs::read_to_string(cache.join("agent-observations.jsonl"))
            .unwrap()
            .lines()
            .count(),
        2,
        "style-only changes are recorded; unchanged observations are coalesced"
    );
    let entries = [json!({"factory":"myrepo","kind":"repo","repoRoot":root})];
    for present in [false, true] {
        let home = tmp.path().join(format!("home-{present}"));
        if present {
            let config = home.join(".config/zeroshot-world/harnesses");
            fs::create_dir_all(&config).unwrap();
            fs::write(
                config.join("demo.toml"),
                descriptor.replace("#ff00aa", "#000000"),
            )
            .unwrap();
        }
        let out = history_with(
            &entries,
            &[],
            &[],
            HistoryOptions {
                home: &home,
                config_dir: &home.join(".config/zeroshot-world"),
                cache_dir: &cache,
                now: NOW as f64,
                record_observations: false,
                match_folder: &folder,
            },
        );
        let replay = agent(&out, "demo-agent:501");
        assert_eq!(replay["harnessStyle"], pink);
        assert_eq!(
            replay["harnessStyleTrail"],
            json!([[(NOW - 60) * 1000, pink], [(NOW - 30) * 1000, green]])
        );
    }
}
