//! Shared filesystem fixtures for the agent discovery and replay integration tests.
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use zeroshot_world_core::host::{Host, default_host, run_strings};
pub const NOW: i64 = 1_797_000_000;
pub fn write(path: &Path, rows: &[Value], sec: i64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        rows.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n",
    )
    .unwrap();
    // Windows requires write access to update a file's timestamps.
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(sec as u64))
        .unwrap();
}

#[test]
fn transcript_fixture_preserves_rows_and_recorded_modified_time() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("sessions/transcript.jsonl");
    let rows = [
        serde_json::json!({"type":"user","message":"First turn"}),
        serde_json::json!({"type":"assistant","message":"Second turn"}),
    ];
    write(&path, &rows, NOW - 30);
    let actual: Vec<Value> = fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(actual, rows);
    assert_eq!(
        fs::metadata(&path).unwrap().modified().unwrap(),
        UNIX_EPOCH + Duration::from_secs((NOW - 30) as u64)
    );
}

pub fn agent<'a>(rows: &'a [Value], id: &str) -> &'a Value {
    rows.iter().find(|a| a["id"] == id).unwrap()
}

pub fn command(args: &[&str], cwd: &Path, stdin: Option<&str>) {
    let r = default_host().run(&run_strings(args), Some(cwd), 10, stdin);
    assert!(r.ok(), "{args:?} {}", r.err);
}

pub fn repo(dir: &Path, name: &str, remote: Option<&str>) -> PathBuf {
    let path = dir.join(name);
    fs::create_dir_all(&path).unwrap();
    command(&["git", "init", "-q"], &path, None);
    command(
        &[
            "git",
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=fixture",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
        &path,
        None,
    );
    if let Some(url) = remote {
        command(&["git", "remote", "add", "origin", url], &path, None)
    }
    path
}

pub fn folder(text: Option<&str>, _: Option<&str>, names: &[String]) -> Option<String> {
    let normalized = text.unwrap_or_default().replace('\\', "/");
    names
        .iter()
        .find(|s| normalized.contains(&format!("/{s}/")))
        .cloned()
}

/// Seed a temporary Codex database using the same bundled SQLite library as the reader.
pub fn seed_threads(dir: &Path, sql: &str) {
    rusqlite::Connection::open(dir.join("state_5.sqlite"))
        .unwrap()
        .execute_batch(sql)
        .unwrap();
}

#[test]
fn seeded_threads_are_readable_with_bundled_sqlite() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("session-数据库");
    fs::create_dir(&dir).unwrap();
    seed_threads(
        &dir,
        "CREATE TABLE threads (id TEXT, title TEXT);
         INSERT INTO threads VALUES ('first', 'Session title');
         INSERT INTO threads VALUES ('engine', sqlite_version());",
    );
    let db = rusqlite::Connection::open_with_flags(
        dir.join("state_5.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    for (id, title) in [("first", "Session title"), ("engine", rusqlite::version())] {
        assert_eq!(
            db.query_row("SELECT title FROM threads WHERE id = ?", [id], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
            title
        );
    }
}
