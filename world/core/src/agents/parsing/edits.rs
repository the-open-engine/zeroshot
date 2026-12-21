//! Lines an agent's file edits add and remove, read from the tool call's own arguments: an edit's old and new text, a
//! written file's content, a patch's `+` and `-` lines. No file is read and no subprocess runs.
use crate::world::collisions::paths::{EditTool, edit_args, edit_paths, edit_tool, patch_text};
use serde_json::{Value, json};
use std::path::Path;

/// Edits published per agent: enough for the map's floaters and a replay window, without growing every snapshot.
const KEPT: usize = 48;

/// Argument pairs that hold an edit's text before and after, across harnesses.
const PAIRS: &[(&str, &str)] = &[
    ("old_string", "new_string"),
    ("old_str", "new_str"),
    ("oldString", "newString"),
    ("oldText", "newText"),
    ("old_text", "new_text"),
    ("TargetContent", "ReplacementContent"),
];
/// Argument keys that hold a whole file's new content.
const CONTENT: &[&str] = &["content", "contents", "file_text", "CodeContent"];
/// Argument keys that hold a list of edits to one file.
const LISTS: &[&str] = &["edits", "ReplacementChunks", "chunks"];

fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return vec![];
    }
    text.strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .collect()
}

/// Lines that differ between `old` and `new` once the lines they share at either end are set aside.
fn replace_delta(old: &str, new: &str) -> (i64, i64) {
    let (a, b) = (lines(old), lines(new));
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let rest = a.len().min(b.len()) - head;
    let tail = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(rest)
        .take_while(|(x, y)| x == y)
        .count();
    (
        (b.len() - head - tail) as i64,
        (a.len() - head - tail) as i64,
    )
}

/// `+` and `-` lines of a patch, leaving out its file headers.
fn patch_delta(patch: &str) -> (i64, i64) {
    let text = patch.replace("\\n", "\n");
    let unified = !text.contains("*** Begin Patch");
    let header = |l: &str| unified && (l.starts_with("+++ ") || l.starts_with("--- "));
    let count = |sign: char| {
        text.lines()
            .filter(|l| l.starts_with(sign) && !header(l))
            .count() as i64
    };
    (count('+'), count('-'))
}

/// One edit's text before and after, or a written file's content.
fn single_delta(args: &Value) -> Option<(i64, i64)> {
    for (old, new) in PAIRS {
        if let Some(new) = args[*new].as_str() {
            return Some(replace_delta(args[*old].as_str().unwrap_or(""), new));
        }
    }
    CONTENT
        .iter()
        .find_map(|k| args[*k].as_str())
        .map(|text| (lines(text).len() as i64, 0))
}

/// Lines a file-editing tool call adds and removes, from its arguments alone. Other tools give `None`.
pub(crate) fn line_delta(kind: &str, args: &Value) -> Option<(i64, i64)> {
    // Which calls edit, and how their arguments read, is the collision paths' one classifier.
    let tool = edit_tool(kind)?;
    let args = edit_args(args);
    if tool == EditTool::Patch {
        return patch_text(&args).map(patch_delta);
    }
    if let Some(list) = LISTS.iter().find_map(|k| args[*k].as_array()) {
        return Some(
            list.iter()
                .filter_map(single_delta)
                .fold((0, 0), |s, d| (s.0 + d.0, s.1 + d.1)),
        );
    }
    single_delta(&args)
}

/// One edit as published: when, lines added and removed, and the edited file's name (empty when unknown).
#[derive(Clone, Debug, PartialEq)]
struct Edit {
    at: i64,
    added: i64,
    removed: i64,
    file: String,
}

/// An agent's recent edits and the lines all of them added and removed.
#[derive(Clone, Debug, Default)]
pub(crate) struct Edits {
    trail: Vec<Edit>,
    added: i64,
    removed: i64,
}

impl Edits {
    /// Count a tool call made at `at` (milliseconds) if it edits a file and changes at least one line.
    pub fn push(&mut self, at: Option<i64>, kind: &str, args: &Value) -> bool {
        let (Some(at), Some((added, removed))) = (at, line_delta(kind, args)) else {
            return false;
        };
        if added == 0 && removed == 0 {
            return false;
        }
        let file = edit_paths(kind, args)
            .first()
            .and_then(|p| Path::new(p).file_name()?.to_str().map(str::to_owned))
            .unwrap_or_default();
        self.added += added;
        self.removed += removed;
        self.trail.push(Edit {
            at,
            added,
            removed,
            file,
        });
        if self.trail.len() > KEPT * 2 {
            self.trail.drain(..self.trail.len() - KEPT);
        }
        true
    }

    pub fn fields(&self) -> Value {
        if self.trail.is_empty() {
            return json!({});
        }
        let from = self.trail.len().saturating_sub(KEPT);
        let trail: Vec<Value> = self.trail[from..]
            .iter()
            .map(|e| json!([e.at, e.added, e.removed, e.file]))
            .collect();
        json!({"editTrail": trail, "linesAdded": self.added, "linesRemoved": self.removed})
    }
}

/// The fields `Edits::fields` wrote on `from`, copied to `to`.
pub(crate) fn copy_edit_fields(from: &Value, to: &mut Value) {
    for key in FIELDS {
        if let Some(v) = from.get(key) {
            to[key] = v.clone();
        }
    }
}

const FIELDS: [&str; 3] = ["editTrail", "linesAdded", "linesRemoved"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_counts_only_the_lines_it_changes() {
        // Claude `Edit`: shared context lines at either end are not changes.
        let edit = json!({"file_path":"/r/src/auth.ts","old_string":"a\nb\nc\nd","new_string":"a\nB\nB2\nd"});
        assert_eq!(line_delta("Edit", &edit), Some((2, 2)));
        // OpenCode and pi spell the pair differently.
        assert_eq!(
            line_delta("edit", &json!({"oldString":"x","newString":"x\ny\nz"})),
            Some((2, 0))
        );
        // A whole file written counts every line once, a trailing newline included.
        assert_eq!(
            line_delta("Write", &json!({"file_path":"a.rs","content":"1\n2\n3\n"})),
            Some((3, 0))
        );
        // MultiEdit sums its edits; Codex passes arguments as a JSON string.
        let multi = json!({"edits":[{"old_string":"a","new_string":"b"},{"old_string":"","new_string":"c\nd"}]});
        assert_eq!(
            line_delta("MultiEdit", &json!(multi.to_string())),
            Some((3, 1))
        );
        assert_eq!(
            line_delta("Bash", &json!({"command":"echo hi > a.txt"})),
            None
        );
    }

    /// One classifier owns edit tools: a call counted for its lines also keeps its file, so a Gemini `replace` or
    /// a Claude text-editor call never floats `+N -M` without a name.
    #[test]
    fn every_counted_edit_keeps_its_file_name() {
        for (kind, args) in [
            (
                "replace",
                json!({"file_path":"/r/src/a.ts","old_string":"x","new_string":"y\nz"}),
            ),
            (
                "str_replace_based_edit_tool",
                json!({"command":"str_replace","path":"/r/src/a.ts","old_str":"x","new_str":"y\nz"}),
            ),
        ] {
            let mut edits = Edits::default();
            edits.push(Some(5), kind, &args);
            assert_eq!(
                edits.fields()["editTrail"],
                json!([[5, 2, 1, "a.ts"]]),
                "{kind}"
            );
        }
    }

    #[test]
    fn a_patch_counts_its_plus_and_minus_lines_but_not_its_headers() {
        let codex = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-old\n+new\n+more\n*** Add File: b.rs\n+one\n*** End Patch";
        assert_eq!(line_delta("apply_patch", &json!(codex)), Some((3, 1)));
        let unified = "--- a/x.ts\n+++ b/x.ts\n@@ -1,2 +1,2 @@\n ctx\n-gone\n+here";
        assert_eq!(
            line_delta("functions.apply_patch", &json!({"input":unified})),
            Some((1, 1))
        );
    }
}
