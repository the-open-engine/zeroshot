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
    fs::File::open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(sec as u64))
        .unwrap();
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
    names
        .iter()
        .find(|s| text.unwrap_or_default().contains(&format!("/{s}/")))
        .cloned()
}

/// Seed a temporary Codex database using the same platform SQLite library as the reader.
pub fn seed_threads(dir: &Path, sql: &str) {
    use std::ffi::{CString, c_char, c_int, c_void};
    type Callback =
        unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int;
    #[cfg_attr(target_os = "windows", link(name = "winsqlite3"))]
    #[cfg_attr(not(target_os = "windows"), link(name = "sqlite3"))]
    unsafe extern "C" {
        fn sqlite3_open(path: *const c_char, db: *mut *mut c_void) -> c_int;
        fn sqlite3_exec(
            db: *mut c_void,
            sql: *const c_char,
            cb: Option<Callback>,
            arg: *mut c_void,
            err: *mut *mut c_char,
        ) -> c_int;
        fn sqlite3_close(db: *mut c_void) -> c_int;
    }
    let path = CString::new(dir.join("state_5.sqlite").to_str().unwrap()).unwrap();
    let sql = CString::new(sql).unwrap();
    let mut db = std::ptr::null_mut();
    // SAFETY: the strings outlive the calls, and this fixture owns the connection until close.
    let result = unsafe {
        let status = sqlite3_open(path.as_ptr(), &mut db);
        let result = if status == 0 {
            sqlite3_exec(
                db,
                sql.as_ptr(),
                None,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } else {
            status
        };
        sqlite3_close(db);
        result
    };
    assert_eq!(result, 0, "failed to seed Codex threads");
}
