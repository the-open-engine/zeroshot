// Private fixture inspection, never a public command or run alias.
use serde_json::{Value, json};
use std::path::Path;

pub fn current(state: &Path, run: &str) -> String {
    let mut selected = run.to_owned();
    let mut seen = std::collections::HashSet::new();
    while seen.insert(selected.clone()) {
        let directory = state.join("runs").join(&selected);
        let Some(next) = std::fs::read(directory.join("workspace-recovery.json"))
            .ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|record| record["successorRunId"].as_str().map(str::to_owned)) else { break; };
        let child = state.join("runs").join(&next);
        if !child.join("runs.sqlite3").is_file() { break; }
        selected = next;
    }
    selected
}

pub fn snapshot(state: &Path, run: &str) -> Value {
    let ledger = rusqlite::Connection::open_with_flags(
        state.join("runs").join(run).join("runs.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ).unwrap();
    let text: String = ledger.query_row("SELECT stored_json FROM v2_runs WHERE run_id = ?", [run], |row| row.get(0)).unwrap();
    let stored: Value = serde_json::from_str(&text).unwrap();
    let snapshot = &stored["snapshot"];
    json!({"status":{"phase":snapshot["phase"],"terminalResult":snapshot["terminal"]}})
}
