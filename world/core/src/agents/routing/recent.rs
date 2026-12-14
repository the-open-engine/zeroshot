//! Recent-action and text-fallback resolution for an agent's active folder and file.
use super::paths::{is_bare_folder, pick_edit_file, pick_work_file, top_folder};
use crate::{
    agents::{MatchFolderFn, values::array},
    repo::git_tools::{is_ignored_work_path, is_relative_boundary, match_folder_under_root},
};
use serde_json::{Value, json};
use std::path::Path;

fn token_end(rest: &str) -> usize {
    rest.find(|c: char| c.is_whitespace() || "\"'`<>|&,;()[]{}\\".contains(c))
        .unwrap_or(rest.len())
}

fn strip_line_suffix(cand: &str) -> &str {
    let Some((head, tail)) = cand.rsplit_once(':') else {
        return cand;
    };
    if tail.is_empty() || !tail.bytes().all(|b| b.is_ascii_digit()) {
        return cand;
    }
    let Some((head2, tail2)) = head.rsplit_once(':') else {
        return head;
    };
    if !tail2.is_empty() && tail2.bytes().all(|b| b.is_ascii_digit()) {
        head2
    } else {
        head
    }
}

fn has_file_extension(cand: &str) -> bool {
    let base = cand.rsplit('/').next().unwrap_or("");
    let Some((stem, ext)) = base.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && !ext.is_empty()
        && ext.len() <= 10
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn valid_text_rel_path(cand: &str, min_len: usize) -> bool {
    cand.len() > min_len
        && !cand.contains(['*', '?'])
        && has_file_extension(cand)
        && !is_ignored_work_path(cand)
        && !cand
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
}

/// The last file a command or summary names relative to the checkout, such as `web/src/app.ts:42`, when it is there.
pub(super) fn match_text_file(
    text: Option<&str>,
    roots: &[String],
    folder_names: &[String],
) -> Option<String> {
    let text = text?;
    let mut best: Option<(usize, String)> = None;
    for folder in folder_names {
        let needle = format!("{folder}/");
        for (at, _) in text.match_indices(&needle) {
            if !is_relative_boundary(&text[..at]) {
                continue;
            }
            let rest = &text[at..];
            let raw = rest[..token_end(rest)].trim_end_matches(['.', ',', ':', ';', '/']);
            let cand = strip_line_suffix(raw).trim_end_matches(['.', ',', ':', ';', '/']);
            if valid_text_rel_path(cand, needle.len())
                && best.as_ref().is_none_or(|(pos, _)| at >= *pos)
                && roots.iter().any(|r| Path::new(r).join(cand).is_file())
            {
                best = Some((at, cand.to_owned()));
            }
        }
    }
    best.map(|(_, path)| path)
}

pub(super) fn match_text_folder(
    text: Option<&str>,
    roots: &[String],
    names: &[String],
    matcher: MatchFolderFn<'_>,
) -> Option<String> {
    let raw = text?;
    if names.is_empty() {
        return None;
    }
    for root in roots {
        if let Some(hit) = match_folder_under_root(raw, root, names) {
            return Some(hit);
        }
    }
    matcher(text, roots.first().map(String::as_str), names)
}

fn skip_text_match(kind: &str) -> bool {
    matches!(
        kind.to_ascii_lowercase().as_str(),
        "health" | "agent" | "task" | "invoke_subagent" | "subagent"
    )
}

fn resolve_item_location(
    item: &Value,
    item_paths: Option<&Value>,
    roots: &[String],
    names: &[String],
    matcher: MatchFolderFn<'_>,
) -> (Option<String>, Option<String>) {
    if let Some(ef) = pick_edit_file(array(&item["editPaths"]), roots, names) {
        return (top_folder(&ef, names), Some(ef));
    }
    let path_list = item_paths.map(array).unwrap_or(&[]);
    let raw_file = pick_work_file(path_list, roots, names);
    let text = item["text"].as_str();
    let kind = item["kind"].as_str().unwrap_or("");
    if let Some(rf) = raw_file {
        if !is_bare_folder(&rf, names) {
            return (top_folder(&rf, names), Some(rf));
        }
        let matching_text_file = (!skip_text_match(kind))
            .then(|| match_text_file(text, roots, names))
            .flatten()
            .filter(|f| top_folder(f, names).as_deref() == Some(rf.as_str()));
        return (Some(rf), matching_text_file);
    }
    if skip_text_match(kind) {
        return (None, None);
    }
    // A command such as `cd <checkout> && edit docs/x.md` carries the bare checkout as its only
    // path, so still read relative files that exist under the checkout from its text.
    if let Some(tf) = match_text_file(text, roots, names) {
        return (top_folder(&tf, names), Some(tf));
    }
    // Paths that resolved to nothing in this checkout point elsewhere, so don't guess a folder
    // from a bare name in the text.
    if !path_list.is_empty() {
        return (None, None);
    }
    (match_text_folder(text, roots, names, matcher), None)
}

pub(super) fn apply_recent_item(
    item: &mut Value,
    roots: &[String],
    names: &[String],
    matcher: MatchFolderFn<'_>,
    state: &mut (Option<String>, Option<String>),
) {
    let item_paths = item.as_object_mut().and_then(|map| {
        map.remove("folder");
        map.remove("_paths")
    });
    let (item_folder, item_file) =
        resolve_item_location(item, item_paths.as_ref(), roots, names, matcher);
    if let Some(hit) = item_folder {
        item["folder"] = json!(hit);
        if item_file.is_some() {
            state.1 = item_file;
        } else if state
            .1
            .as_deref()
            .and_then(|f| top_folder(f, names))
            .as_deref()
            != Some(hit.as_str())
        {
            state.1 = None;
        }
        state.0 = Some(hit);
    } else if let Some(file) = item_file {
        state.0 = None;
        state.1 = Some(file);
    }
}

pub(super) fn strip_private_items(items: &mut Value) {
    let Some(list) = items.as_array_mut() else {
        return;
    };
    for item in list {
        if let Some(map) = item.as_object_mut() {
            map.retain(|k, _| !k.starts_with('_'));
        }
    }
}
