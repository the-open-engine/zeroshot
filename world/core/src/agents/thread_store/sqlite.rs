//! Safe read-only SQLite access (bundled SQLite) for Codex thread metadata.
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde_json::{Map, Value, json};
use std::path::Path;
use std::time::Duration;

fn cell(raw: ValueRef<'_>) -> Value {
    match raw {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => json!(n),
        ValueRef::Real(f) => json!(f),
        ValueRef::Text(bytes) => json!(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(_) => Value::Null,
    }
}

pub(crate) fn select(path: &Path, sql: &str) -> Option<Vec<Value>> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(1500));
    let mut stmt = conn.prepare(sql).ok()?;
    let names: Vec<String> = stmt.column_names().into_iter().map(str::to_owned).collect();
    let mut rows = stmt.query([]).ok()?;
    let mut out = Vec::new();
    while let Ok(Some(row)) = rows.next() {
        let mut obj = Map::new();
        for (i, name) in names.iter().enumerate() {
            let val = row.get_ref(i).map(cell).unwrap_or(Value::Null);
            obj.insert(name.clone(), val);
        }
        out.push(Value::Object(obj));
    }
    Some(out)
}

pub(super) fn threads_or(
    home: &Path,
    d: &crate::agents::harnesses::Descriptor,
    sql: &str,
    fallback: &str,
) -> Vec<Value> {
    let Some(db) = d.transcript.paths(home).into_iter().max() else {
        return Vec::new();
    };
    select(&db, sql)
        .or_else(|| select(&db, fallback))
        .unwrap_or_default()
}
