//! Drive the user's binary entry point with local, offline session metadata.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // Fixture helpers outside #[test] fns.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Child,
    time::{Duration, Instant},
};
use tempfile::{TempDir, tempdir};
use zeroshot_world_core::host::{self, Host};

struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    home: PathBuf,
    cwd: PathBuf,
    env: BTreeMap<String, String>,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).unwrap();
        for (name, script) in [
            (
                "ps",
                "[ ! -f \"$HOME/processes\" ] || /bin/cat \"$HOME/processes\"",
            ),
            (
                "lsof",
                "[ ! -f \"$HOME/open-files\" ] || /bin/cat \"$HOME/open-files\"",
            ),
            ("tmux", "exit 1"),
            ("zeroshot", r#"exec python3 "$HOME/bin/run-reader.py" "$@""#),
        ] {
            let path = bin.join(name);
            fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(home.join("runs"), "{\"runs\":[]}").unwrap();
        fs::write(bin.join("run-reader.py"), include_str!("run-reader.py")).unwrap();
        let cwd = repo(&root, "current");
        let env = BTreeMap::from([
            ("HOME".into(), home.to_str().unwrap().into()),
            ("PI_CODING_AGENT_SESSION_DIR".into(), String::new()),
            ("ZEROSHOT_WORLD_AGENT_FEED".into(), String::new()),
            ("PATH".into(), format!("{}:/usr/bin:/bin", bin.display())),
            (
                "ZEROSHOT_BIN".into(),
                bin.join("zeroshot").to_str().unwrap().into(),
            ),
        ]);
        Self {
            _dir: dir,
            root,
            home,
            cwd,
            env,
        }
    }
    fn recent(&self, name: &str, age: i64) -> PathBuf {
        let root = repo(&self.root, name);
        let path = self
            .home
            .join(format!(".claude/projects/{name}/{name}.jsonl"));
        let at = host::fmt_iso_secs(time::OffsetDateTime::now_utc() - time::Duration::days(age));
        write(
            &path,
            json!({"type":"user", "cwd":root, "timestamp":at, "message":{"content":"Update code"}}),
        );
        root
    }
    fn snapshot(&self, paths: &[&str]) -> Value {
        let mut cmd = vec![
            env!("CARGO_BIN_EXE_zeroshot-world").into(),
            "--json".into(),
            "--include-agents".into(),
        ];
        cmd.extend(paths.iter().map(|p| p.to_string()));
        let result = host::run_subprocess_env(&cmd, Some(&self.cwd), Some(&self.env), 30, None);
        assert!(result.ok(), "{}", result.text());
        let data: Value = serde_json::from_str(&result.out).unwrap();
        schema::validate(&data);
        assert!(data.get("loading").is_none() && data.get("hydrating").is_none());
        data
    }
    fn server(&self, paths: &[&str]) -> Server {
        let mut cmd = vec!["/usr/bin/env".into()];
        cmd.extend(self.env.iter().map(|(k, v)| format!("{k}={v}")));
        cmd.extend([
            env!("CARGO_BIN_EXE_zeroshot-world").into(),
            "--no-open".into(),
            "--include-agents".into(),
            "--port".into(),
            "0".into(),
        ]);
        cmd.extend(paths.iter().map(|p| p.to_string()));
        let mut child = host::spawn_streaming(&cmd, Some(&self.cwd)).unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = line
            .trim()
            .strip_prefix("zeroshot-world: http://")
            .unwrap()
            .trim_end_matches('/')
            .to_owned();
        Server { child, address }
    }
}
struct Server {
    child: Child,
    address: String,
}
impl Drop for Server {
    fn drop(&mut self) {
        host::terminate_process_group(&mut self.child, Duration::from_millis(300));
    }
}
impl Server {
    fn status(&self) -> Value {
        self.request("GET", "/status.json", json!(null)).1
    }
    fn request(&self, method: &str, route: &str, body: Value) -> (u16, Value) {
        let (status, text) = self.request_text(method, route, body);
        (status, serde_json::from_str(&text).unwrap())
    }
    fn request_text(&self, method: &str, route: &str, body: Value) -> (u16, String) {
        let body = body.to_string();
        let mut stream = TcpStream::connect(&self.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .write_all(
                format!(
                    "{method} {route} HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    self.address, self.address, body.len()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        let (headers, body) = reply.split_once("\r\n\r\n").unwrap();
        (
            headers.split_whitespace().nth(1).unwrap().parse().unwrap(),
            body.to_owned(),
        )
    }
    fn until(&self, check: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(35);
        loop {
            let data = self.status();
            if check(&data) {
                return data;
            }
            assert!(Instant::now() < deadline, "discovery timeout: {data}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
fn write(path: &Path, row: Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("{row}\n")).unwrap();
}
fn repo(base: &Path, name: &str) -> PathBuf {
    let root = base.join(name);
    fs::create_dir_all(&root).unwrap();
    let result = host::default_host().run(
        &host::run_strings(&["git", "init", "-q"]),
        Some(&root),
        10,
        None,
    );
    assert!(result.ok(), "{}", result.text());
    root.canonicalize().unwrap()
}
fn contains(data: &Value, root: &Path) -> bool {
    data["factories"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["repoRoot"] == root.to_str().unwrap())
}

fn record_installed_tool_use(f: &Fixture, project: &Path) -> PathBuf {
    let brew = repo(&f.root, "package-manager");
    fs::create_dir_all(brew.join("bin")).unwrap();
    fs::create_dir_all(brew.join("Library/Homebrew")).unwrap();
    fs::write(brew.join("Library/Homebrew/brew.sh"), "").unwrap();
    fs::write(brew.join("bin/brew"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(brew.join("bin/brew"), fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(brew.join("bin/brew"), f.home.join("bin/brew")).unwrap();
    let tool = brew.join("bin/python3");
    fs::write(&tool, "").unwrap();
    let slug = zeroshot_world_core::agents::project_dir(project.to_str().unwrap());
    write(
        &f.home
            .join(".claude/projects")
            .join(slug)
            .join("session.jsonl"),
        json!({
            "type": "assistant", "cwd": project, "timestamp": host::fmt_iso_secs(time::OffsetDateTime::now_utc()),
            "message": {"content": [{"type": "tool_use", "name": "Bash",
                "input": {"command": format!("{} --version", tool.display())}}]}
        }),
    );
    brew
}

#[test]
fn zero_config_discovers_recent_repos_and_keeps_explicit_scope() {
    let f = Fixture::new();
    let recent = repo(&f.root, "recent");
    let brew = record_installed_tool_use(&f, &recent);
    let dormant = f.recent("dormant", 20);
    let expired = f.recent("expired", 31);
    let configured = repo(&f.root, "configured");
    let targets = f.home.join(".config/zeroshot-world/targets");
    fs::create_dir_all(targets.parent().unwrap()).unwrap();
    fs::write(targets, configured.to_str().unwrap()).unwrap();
    write(
        &f.home.join(".config/zeroshot-world/markers/build.jsonl"),
        json!({
            "id":"build", "kind":"ci", "repo":configured, "at":"2026-12-01T10:00:00Z",
            "severity":"ok", "future":{"result":42}
        }),
    );
    let data = f.snapshot(&[]);
    for root in [&f.cwd, &recent, &dormant, &configured] {
        assert!(contains(&data, root), "missing {}", root.display());
    }
    assert_eq!(data["markers"][0]["future"]["result"], 42);
    assert!(!contains(&data, &expired));
    assert_eq!(data["externalAgentTimeline"].as_array().unwrap().len(), 2);
    assert!(!contains(&data, &brew));
    let scoped = f.snapshot(&[".", recent.to_str().unwrap(), brew.to_str().unwrap()]);
    assert_eq!(scoped["factories"].as_array().unwrap().len(), 3);
    assert!(contains(&scoped, &f.cwd) && contains(&scoped, &recent) && contains(&scoped, &brew));
    let history = scoped["externalAgentTimeline"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["repoRoot"], json!(recent));
}

#[test]
fn workspace_children_are_discovered_without_importing_unrecorded_processes() {
    let mut f = Fixture::new();
    let workspace = f.root.join("workspace");
    let first = repo(&workspace, "first");
    let second = repo(&workspace, "second");
    f.cwd = workspace;
    let initial = f.snapshot(&[]);
    assert!(contains(&initial, &first) && contains(&initial, &second));
    let new = repo(&f.root, "new-agent");
    // A running process without recorded activity must never add a replay target.
    fs::write(
        f.home.join("processes"),
        "719 1 0.0 S Tue Dec 8 12:00:00 2026 pi\n",
    )
    .unwrap();
    fs::write(
        f.home.join("open-files"),
        format!("p719\nfcwd\nn{}\n", new.display()),
    )
    .unwrap();
    let data = f.snapshot(&[]);
    assert!(contains(&data, &first) && contains(&data, &second) && !contains(&data, &new));
    assert_eq!(data["externalAgents"], json!([]));
    let isolated = f.snapshot(&[first.to_str().unwrap()]);
    assert!(!contains(&isolated, &new));
    assert!(isolated["externalAgents"].as_array().unwrap().is_empty());
}

#[test]
fn native_recent_session_stores_discover_all_remaining_harnesses() {
    let f = Fixture::new();
    let now = time::OffsetDateTime::now_utc();
    let secs = now.unix_timestamp();
    let ms = secs * 1000;
    let stamp = host::fmt_iso_secs(now);
    let pi = repo(&f.root, "pi");
    let copilot = repo(&f.root, "copilot");
    write(
        &f.home.join(".pi/agent/sessions/project/one.jsonl"),
        json!({"type":"session", "cwd":pi, "timestamp":stamp}),
    );
    write(
        &f.home.join(".copilot/session-state/one/events.jsonl"),
        json!({"type":"session.start", "timestamp":stamp,"data":{"context":{"cwd":copilot}}}),
    );
    let agy = repo(&f.root, "agy");
    write(
        &f.home
            .join(".gemini/antigravity-cli/brain/one/.system_generated/logs/transcript.jsonl"),
        json!({"created_at":stamp, "tool_calls":[{"arguments":{"Path":agy.join("src/main.rs")}}]}),
    );
    for (name, file, schema, insert) in [
        (
            "codex",
            ".codex/state_5.sqlite",
            "CREATE TABLE threads(id TEXT, title TEXT, cwd TEXT, created_at INT, updated_at INT, model TEXT, rollout_path TEXT)",
            format!("INSERT INTO threads VALUES ('one','Code',?1,{secs},{secs},'model','')"),
        ),
        (
            "opencode",
            ".local/share/opencode/opencode.db",
            "CREATE TABLE session(id TEXT, title TEXT, directory TEXT, time_created INT, time_updated INT)",
            format!("INSERT INTO session VALUES ('one','Code',?1,{ms},{ms})"),
        ),
        (
            "hermes",
            ".hermes/state.db",
            "CREATE TABLE sessions(id TEXT, cwd TEXT, title TEXT, model TEXT, started_at REAL, ended_at REAL); CREATE TABLE messages(session_id TEXT,timestamp REAL)",
            format!("INSERT INTO sessions VALUES ('one',?1,'Code','model',{secs},{secs})"),
        ),
    ] {
        let root = repo(&f.root, name);
        let db = f.home.join(file);
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let conn = rusqlite::Connection::open(db).unwrap();
        conn.execute_batch(schema).unwrap();
        conn.execute(&insert, [root.to_str().unwrap()]).unwrap();
    }
    let data = f.snapshot(&[]);
    for name in ["pi", "copilot", "agy", "codex", "opencode", "hermes"] {
        assert!(
            contains(&data, &f.root.join(name).canonicalize().unwrap()),
            "missing {name}: {data}"
        );
    }
    assert_eq!(data["externalAgentTimeline"].as_array().unwrap().len(), 6);
}

#[test]
fn old_runs_completed_recently_appear_in_json_and_server_without_retracing() {
    let f = Fixture::new();
    let now = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;
    let day = 86_400_000;
    let recent = repo(&f.root, "recently-finished");
    let expired = repo(&f.root, "expired-run");
    let recent_id = format!("{:012x}-0000-7000-8000-000000000001", now - 31 * day);
    let expired_id = format!("{:012x}-0000-7000-8000-000000000002", now - 40 * day);
    let runs = [
        (&recent_id, &recent, now - 1000),
        (&expired_id, &expired, now - 31 * day),
    ];
    let mut rows = Vec::new();
    for (id, root, ended) in runs {
        rows.push(json!({"runId":id, "cwd":root, "title":"Code", "atCursor":"terminal", "status":{"phase":"finished"}}));
        write(
            &f.home.join(format!("terminal-{id}")),
            json!([{"recordedAt":ended,"event":{"kind":"terminal","result":{"status":"succeeded","output":null}}}]),
        );
    }
    write(&f.home.join("runs"), json!({"runs":rows}));
    let scoped = f.snapshot(&["."]);
    assert_eq!(scoped["expeditionTimeline"], json!([]));
    let calls = f.home.join("history-calls");
    assert!(
        !calls.exists(),
        "explicit scope must reject unrelated runs before reading history"
    );
    let data = f.snapshot(&[]);
    assert!(contains(&data, &recent));
    assert!(!contains(&data, &expired));
    // A finished run is history, never a live expedition.
    assert_eq!(data["expeditions"], json!([]));
    let timeline = data["expeditionTimeline"].as_array().unwrap();
    assert_eq!(timeline.len(), 1);
    assert_eq!(timeline[0]["run"], recent_id);
    assert_eq!(timeline[0]["attachedTo"], "recently-finished");
    let ended = time::OffsetDateTime::from_unix_timestamp((now - 1000) / 1000).unwrap();
    assert_eq!(timeline[0]["ended"], host::fmt_iso_secs(ended));
    let watched = fs::read_to_string(&calls).unwrap();
    assert_eq!(watched.lines().count(), 2);
    let server = f.server(&[]);
    let live = server.until(|s| contains(s, &recent) && s.get("hydrating").is_none());
    assert_eq!(live["expeditionTimeline"], data["expeditionTimeline"]);
    assert!(!contains(&live, &expired));
    let reread = fs::read_to_string(&calls).unwrap();
    assert_eq!(reread.lines().count(), watched.lines().count() * 2);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(
        fs::read_to_string(calls).unwrap(),
        reread,
        "unchanged readers reuse terminal history"
    );
}

#[path = "discovery/activity.rs"]
mod activity;

#[path = "discovery/protected_folders.rs"]
mod protected_folders;

#[path = "discovery/worktrees.rs"]
mod worktrees;

#[path = "discovery/schema.rs"]
mod schema;

#[path = "discovery/startup_contract.rs"]
mod startup_contract;

#[path = "discovery/agent_feeds.rs"]
mod agent_feeds;
