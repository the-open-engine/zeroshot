use super::values::string;
use serde_json::Value;

mod stores;
pub(super) use stores::conversation_titles;

/// A branch-message header owns identity even when the filename has another key.
pub(super) fn session_identity(row: &Value) -> Option<&str> {
    (row["type"] == "session")
        .then(|| row["id"].as_str().filter(|id| !id.is_empty()))
        .flatten()
}

/// Rank and text of a Claude session-name row: `custom-title` (a user rename) over `ai-title` over
/// `summary`. Raw prompts are not names, so they are left to the history reader's fallback.
pub(super) fn claude_title(row: &Value) -> Option<(u8, &str)> {
    let (rank, key) = match string(&row["type"]) {
        "custom-title" => (4, "customTitle"),
        "ai-title" => (3, "aiTitle"),
        "summary" => (2, "summary"),
        _ => return None,
    };
    row[key]
        .as_str()
        .or(row["title"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| (rank, s))
}

#[cfg(test)]
mod tests;
