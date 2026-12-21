//! Shared atomic JSON cache I/O and millisecond timestamp formatting.
use std::fs;
use std::path::Path;

use serde_json::{Map, Value};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::host::fmt_iso_secs;

pub fn iso_ms(ms: Option<i64>) -> Option<String> {
    let ms = ms?;
    let dt = OffsetDateTime::from_unix_timestamp_nanos((ms as i128) * 1_000_000).ok()?;
    Some(fmt_iso_secs(dt))
}

pub fn parse_time(raw: Option<&str>) -> Option<OffsetDateTime> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    OffsetDateTime::parse(text, &Rfc3339).ok().or_else(|| {
        let with_tz = if text.ends_with('Z') || text.contains('+') {
            text.to_owned()
        } else {
            format!("{text}Z")
        };
        OffsetDateTime::parse(&with_tz, &Rfc3339).ok()
    })
}

pub fn parse_ms(value: &Value) -> Option<i64> {
    if let Some(n) = value.as_f64() {
        let ms = if n < 1e12 { n * 1000.0 } else { n };
        return Some(ms as i64);
    }
    let dt = parse_time(value.as_str())?;
    Some((dt.unix_timestamp_nanos() / 1_000_000) as i64)
}

pub fn load_json_cache(path: &Path) -> Map<String, Value> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Map::new();
    };
    serde_json::from_str::<Value>(&raw)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub fn save_json_cache(path: &Path, payload: &Map<String, Value>) {
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let Ok(encoded) = serde_json::to_string(payload) else {
        return;
    };
    if fs::write(&tmp, encoded).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}
