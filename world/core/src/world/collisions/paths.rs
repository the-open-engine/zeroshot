//! Preserve explicit edit targets before display summaries truncate tool input.
use serde_json::Value;
use std::borrow::Cow;

/// The kind of file-editing tool a call names. The one list of edit tools in core: collisions read their paths and
/// agent edit deltas read their line counts from the same calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditTool {
    /// A patch whose text names its files (`apply_patch`, `patch`).
    Patch,
    /// Any other edit, write or create call naming one file.
    Edit,
}

/// The edit tool a call's name is, if any: `mcp__fs__edit_file` and `functions.edit` are `edit_file` and `edit`.
pub fn edit_tool(kind: &str) -> Option<EditTool> {
    let tail = kind.rsplit('.').next().unwrap_or(kind);
    let name = tail.rsplit("__").next().unwrap_or(tail).to_lowercase();
    match name.as_str() {
        "apply_patch" | "patch" => Some(EditTool::Patch),
        "edit"
        | "create"
        | "write_to_file"
        | "file_write"
        | "file_edit"
        | "str_replace"
        | "str_replace_editor"
        | "str_replace_based_edit_tool"
        | "replace"
        | "write"
        | "multiedit"
        | "write_file"
        | "edit_file"
        | "create_file"
        | "replace_string_in_file"
        | "replace_file_content"
        | "multi_replace_file_content" => Some(EditTool::Edit),
        _ => None,
    }
}

/// A call's arguments as given, or parsed when a harness passes them as a JSON string.
pub fn edit_args(args: &Value) -> Cow<'_, Value> {
    match args
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
    {
        Some(parsed) => Cow::Owned(parsed),
        None => Cow::Borrowed(args),
    }
}

/// A patch call's patch text: the bare argument or its `patch`, `patchText` or `input` field.
pub fn patch_text(args: &Value) -> Option<&str> {
    args.as_str()
        .or(args["patch"].as_str())
        .or(args["patchText"].as_str())
        .or(args["input"].as_str())
}

pub fn edit_paths(kind: &str, args: &Value) -> Vec<String> {
    let Some(tool) = edit_tool(kind) else {
        return Vec::new();
    };
    let args = edit_args(args);
    if tool == EditTool::Patch {
        let paths = patch_paths(patch_text(&args).unwrap_or(""));
        if !paths.is_empty() {
            return paths;
        }
    }
    for key in [
        "file_path",
        "path",
        "filePath",
        "TargetFile",
        "target_file",
        "Path",
    ] {
        if let Some(path) = args[key].as_str() {
            return vec![path.to_owned()];
        }
    }
    // Older producers retain only the path as their display text.
    args.as_str()
        .filter(|s| !s.contains('\n'))
        .map(|s| vec![s.to_owned()])
        .unwrap_or_default()
}

fn patch_paths(raw: &str) -> Vec<String> {
    raw.replace("\\n", "\n")
        .lines()
        .filter_map(|line| {
            [
                "*** Update File: ",
                "*** Add File: ",
                "*** Delete File: ",
                "*** Move to: ",
            ]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .map(str::to_owned)
        })
        .collect()
}
