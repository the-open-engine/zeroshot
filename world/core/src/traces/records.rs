//! Common accessors for the optional fields in replay and agent JSON records.
use serde_json::Value;

pub(crate) fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(crate) fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// Explicit bindings must identify one owner before titles can assign its history.
/// Legacy unbound runs may use a title only when it matches one entry.
pub(crate) fn title_owner(
    run: &Value,
    entries: &[Value],
    matches: impl Fn(&Value) -> bool,
) -> Option<usize> {
    let id = string(&run["repoId"]);
    let name = string(&run["attachedTo"]);
    let slug = string(&run["source"]["repository"]);
    let bound = !id.is_empty() || !name.is_empty() || !slug.is_empty();
    let owners: Vec<_> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            (id.is_empty() || entry["repoId"] == id)
                && (name.is_empty() || entry["factory"] == name)
                && (!id.is_empty()
                    || slug.is_empty()
                    || entry["webUrl"]
                        .as_str()
                        .and_then(|url| crate::repo::git_tools::normalize_slug(url, None))
                        .is_some_and(|owner| {
                            owner.trim_end_matches('/').eq_ignore_ascii_case(slug)
                        }))
                && (bound || matches(entry))
        })
        .collect();
    let [(index, entry)] = owners.as_slice() else {
        return None;
    };
    matches(entry).then_some(*index)
}

pub(crate) fn truth(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub(crate) fn first<'a>(values: &[&'a Value]) -> &'a Value {
    values
        .iter()
        .copied()
        .find(|v| truth(v))
        .unwrap_or(&Value::Null)
}

pub(crate) fn cut(s: &str, limit: usize) -> String {
    s.chars().take(limit).collect()
}

pub(crate) fn extend(record: &mut Value, patch: Value) {
    if let (Some(map), Value::Object(fields)) = (record.as_object_mut(), patch) {
        map.extend(fields);
    }
}

/// Keep canonical execution evidence when placing a run in another timeline.
pub(super) fn copy_run_evidence(record: &mut Value, run: &Value) {
    for key in [
        "runDetails",
        "origin",
        "parentRunId",
        "parent",
        "revision",
        "startedMs",
        "endedMs",
    ] {
        if let Some(value) = run.get(key) {
            record[key] = value.clone();
        }
    }
}

/// Format structured tool arguments and notes as display text.
pub(crate) fn display(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => format!("[{}]", a.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => {
            let fields = o
                .iter()
                .map(|(k, v)| format!("{}: {}", quoted(k), repr(v)))
                .collect::<Vec<_>>();
            format!("{{{}}}", fields.join(", "))
        }
    }
}

fn repr(value: &Value) -> String {
    value.as_str().map_or_else(|| display(value), quoted)
}

fn quoted(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        push_escaped(&mut out, c, quote);
    }
    out.push(quote);
    out
}

pub(crate) fn display_or_empty(value: &Value) -> String {
    if truth(value) {
        display(value)
    } else {
        String::new()
    }
}

fn push_escaped(out: &mut String, c: char, quote: char) {
    match c {
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        c if c == quote || c == '\\' => {
            out.push('\\');
            out.push(c)
        }
        c if c.is_control() => out.push_str(&format!("\\x{:02x}", u32::from(c))),
        c => out.push(c),
    }
}
