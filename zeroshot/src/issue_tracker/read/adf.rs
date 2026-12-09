//! Atlassian Document Format (ADF) to Markdown for task text.
//!
//! Jira Cloud REST API v3 returns descriptions and comments as ADF JSON. Agents read the Markdown
//! as text, so it is kept as written, without escaping. Malformed nodes render what they can, and
//! unknown nodes keep their text and add `[unsupported: <type>]`. Recursion stays shallow because
//! responses are parsed with `serde_json`'s default nesting limit of 128.

use serde_json::Value;

const INLINE: [&str; 9] = [
    "text",
    "hardBreak",
    "mention",
    "emoji",
    "inlineCard",
    "status",
    "date",
    "placeholder",
    "mediaInline",
];

/// Renders an ADF document as Markdown.
pub(in crate::issue_tracker) fn to_markdown(document: &Value) -> String {
    match document {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        node => block(node).trim().to_owned(),
    }
}

fn kind(node: &Value) -> &str {
    node.get("type").and_then(Value::as_str).unwrap_or("")
}

fn children(node: &Value) -> &[Value] {
    node.get("content")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// A non-blank string attribute.
fn attr<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    let value = node.get("attrs")?.get(key)?;
    value.as_str().filter(|value| !value.trim().is_empty())
}

fn number_attr(node: &Value, key: &str) -> Option<u64> {
    node.get("attrs")?.get(key)?.as_u64()
}

/// The node's child blocks, separated by blank lines.
fn blocks(node: &Value) -> String {
    let parts: Vec<String> = children(node)
        .iter()
        .map(block)
        .filter(|text| !text.trim().is_empty())
        .collect();
    parts.join("\n\n")
}

fn block(node: &Value) -> String {
    match kind(node) {
        "doc" | "mediaSingle" | "mediaGroup" | "listItem" | "taskItem" | "decisionItem"
        | "tableCell" | "tableHeader" => blocks(node),
        "paragraph" => inline(children(node)).trim().to_owned(),
        "heading" => {
            let level = number_attr(node, "level").unwrap_or(1).clamp(1, 6);
            let text = inline(children(node)).replace('\n', " ");
            format!(
                "{} {}",
                "#".repeat(usize::try_from(level).unwrap_or(1)),
                text.trim()
            )
        }
        "bulletList" | "orderedList" | "taskList" | "decisionList" => list(node),
        "codeBlock" => code_block(node),
        "blockquote" => quote(&blocks(node)),
        "panel" => {
            let label = attr(node, "panelType").unwrap_or("panel");
            quote(&format!("**{label}:**\n{}", blocks(node)))
        }
        "expand" | "nestedExpand" => match attr(node, "title") {
            Some(title) => format!("**{}**\n\n{}", title.trim(), blocks(node)),
            None => blocks(node),
        },
        "rule" => "---".to_owned(),
        "table" => table(node),
        "media" => attachment(node),
        "blockCard" | "embedCard" => attr(node, "url").unwrap_or_default().to_owned(),
        other if INLINE.contains(&other) => inline_node(node),
        other => format!("{}\n\n{}", blocks(node), unsupported(other))
            .trim()
            .to_owned(),
    }
}

/// One line per item; an item's later lines are indented to its text.
fn list(node: &Value) -> String {
    let ordered = kind(node) == "orderedList";
    let start = number_attr(node, "order").unwrap_or(1);
    let items: Vec<String> = children(node)
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let marker = match kind(item) {
                "taskItem" if attr(item, "state") == Some("DONE") => "- [x] ".to_owned(),
                "taskItem" => "- [ ] ".to_owned(),
                "listItem" | "decisionItem" if ordered => {
                    let offset = u64::try_from(index).unwrap_or(u64::MAX);
                    format!("{}. ", start.saturating_add(offset))
                }
                "listItem" | "decisionItem" => "- ".to_owned(),
                // A task list nested directly in a task list.
                _ => "  ".to_owned(),
            };
            indent(&block(item), &marker)
        })
        .filter(|text| !text.trim().is_empty())
        .collect();
    items.join("\n")
}

fn indent(text: &str, marker: &str) -> String {
    let pad = " ".repeat(marker.len());
    let lines: Vec<String> = text
        .lines()
        .enumerate()
        .map(|(index, line)| match index {
            0 => format!("{marker}{line}"),
            _ if line.is_empty() => String::new(),
            _ => format!("{pad}{line}"),
        })
        .collect();
    lines.join("\n")
}

fn quote(text: &str) -> String {
    let lines: Vec<String> = text
        .trim()
        .lines()
        .map(|line| format!("> {line}").trim_end().to_owned())
        .collect();
    lines.join("\n")
}

fn code_block(node: &Value) -> String {
    let code: String = children(node)
        .iter()
        .filter_map(|child| child.get("text").and_then(Value::as_str))
        .collect();
    let fence = fence(&code, 3);
    let language = attr(node, "language")
        .filter(|language| !language.contains(|c: char| c.is_whitespace() || c == '`'))
        .unwrap_or("");
    format!(
        "{fence}{language}\n{}\n{fence}",
        code.trim_end_matches('\n')
    )
}

/// A backtick run longer than any inside `text`, and at least `min` long.
fn fence(text: &str, min: usize) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat((longest + 1).max(min))
}

/// A pipe table whose first row is the header; short rows are padded.
fn table(node: &Value) -> String {
    let rows: Vec<Vec<String>> = children(node)
        .iter()
        .map(|row| {
            let cells = children(row).iter();
            cells
                .map(|cell| blocks(cell).replace('|', "\\|").replace('\n', "<br>"))
                .collect()
        })
        .collect();
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return String::new();
    }
    let mut lines = Vec::new();
    for (index, mut cells) in rows.into_iter().enumerate() {
        cells.resize(width, String::new());
        lines.push(format!("| {} |", cells.join(" | ")));
        if index == 0 {
            lines.push(format!("|{}", " --- |".repeat(width)));
        }
    }
    lines.join("\n")
}

fn inline(nodes: &[Value]) -> String {
    nodes.iter().map(inline_node).collect()
}

fn inline_node(node: &Value) -> String {
    match kind(node) {
        "text" => text(node),
        "hardBreak" => "\n".to_owned(),
        "mention" => {
            let name = attr(node, "text").map(|text| text.trim_start_matches('@'));
            format!("@{}", name.or_else(|| attr(node, "id")).unwrap_or("user"))
        }
        "emoji" => attr(node, "text")
            .or_else(|| attr(node, "shortName"))
            .unwrap_or_default()
            .to_owned(),
        "inlineCard" => attr(node, "url").unwrap_or_default().to_owned(),
        "status" => format!("[{}]", attr(node, "text").unwrap_or_default()),
        "date" => date(node),
        "mediaInline" => attachment(node),
        "placeholder" => String::new(),
        other => format!("{} {}", inline(children(node)), unsupported(other))
            .trim_start()
            .to_owned(),
    }
}

fn text(node: &Value) -> String {
    let raw = node.get("text").and_then(Value::as_str).unwrap_or("");
    let marks = node
        .get("marks")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mark = |name: &str| marks.iter().find(|mark| kind(mark) == name);
    let mut out = match mark("code") {
        Some(_) => {
            let fence = fence(raw, 1);
            format!("{fence}{raw}{fence}")
        }
        None => raw.to_owned(),
    };
    for (name, delimiter) in [("em", "*"), ("strong", "**"), ("strike", "~~")] {
        if mark(name).is_some() && !out.trim().is_empty() {
            out = format!("{delimiter}{out}{delimiter}");
        }
    }
    if let Some(href) = mark("link").and_then(|link| attr(link, "href")) {
        out = format!("[{out}]({href})");
    }
    out
}

/// `attrs.timestamp` (Unix milliseconds) as a UTC date, or the raw value when it is not one.
fn date(node: &Value) -> String {
    let timestamp = node.get("attrs").and_then(|attrs| attrs.get("timestamp"));
    let millis = timestamp.and_then(|value| match value.as_str() {
        Some(text) => text.trim().parse::<i64>().ok(),
        None => value.as_i64(),
    });
    millis
        .and_then(|millis| {
            time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000).ok()
        })
        .map_or_else(
            || attr(node, "timestamp").unwrap_or_default().to_owned(),
            |moment| moment.date().to_string(),
        )
}

fn attachment(node: &Value) -> String {
    let name = attr(node, "alt").or_else(|| attr(node, "id"));
    format!("[attachment: {}]", name.unwrap_or("media"))
}

/// The type name is reduced to ASCII letters and digits.
fn unsupported(kind: &str) -> String {
    let name: String = kind
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(64)
        .collect();
    let name = if name.is_empty() { "unknown" } else { &name };
    format!("[unsupported: {name}]")
}

#[cfg(test)]
#[path = "adf/tests.rs"]
mod tests;
