use super::values::{compact, display_or_empty, string};
use crate::host::expand_tilde;
use regex::Regex;
use serde_json::Value;
#[cfg(test)]
use std::path::Path;
use std::sync::LazyLock;

mod edits;
pub(crate) use edits::Edits;
pub(super) use edits::copy_edit_fields;

/// Paths named in a tool call: absolute ones, and relative ones to a file (`src/app.rs`), which resolve against the
/// folder the agent works in. Most tools and shells name files relative to it.
#[allow(clippy::expect_used)] // Literal pattern: compiling it cannot fail at runtime.
static PATHS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(?P<win>(?:\\\\\?\\)?[A-Za-z]:[/\\][^\s"'\x60<>|;),}\]]+)"#,
        r#"|(?P<abs>(?:~/|/(?:Users|home|private|Volumes|opt|srv|tmp|workspace|workspaces|var))[^\s"'\x60<>|;),}\]\\]+)"#,
        r#"|(?:^|[\s"'=(\[:,])(?P<rel>(?:\./)?[A-Za-z0-9_@][A-Za-z0-9_.@-]*(?:[/\\][A-Za-z0-9_.@-]+)+\.[A-Za-z0-9]+)"#,
    ))
    .expect("literal regex")
});
#[allow(clippy::expect_used)] // Literal pattern: compiling it cannot fail at runtime.
static REQUEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<USER_REQUEST>\s*(.*?)\s*</USER_REQUEST>").expect("literal regex")
});
pub fn project_dir(cwd: &str) -> String {
    let mut hash = 0i32;
    let slug: String = cwd
        .encode_utf16()
        .map(|u| {
            hash = hash.wrapping_mul(31).wrapping_add(i32::from(u));
            if u < 128 && (u as u8).is_ascii_alphanumeric() {
                char::from(u as u8)
            } else {
                '-'
            }
        })
        .collect();
    if slug.len() <= 200 {
        return slug;
    }
    let mut n = hash.unsigned_abs();
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit(n % 36, 36).unwrap_or('0'));
        n /= 36;
        if n == 0 {
            break;
        }
    }
    format!(
        "{}-{}",
        &slug[..200],
        digits.into_iter().rev().collect::<String>()
    )
}

pub(super) fn clean_title(v: &Value, fallback: &str) -> String {
    let s = compact(&display_or_empty(v), 90);
    if s.is_empty() { fallback.to_owned() } else { s }
}

pub(super) fn request(text: &str) -> String {
    compact(
        REQUEST
            .captures(text)
            .and_then(|m| m.get(1))
            .map_or(text, |m| m.as_str()),
        90,
    )
}

/// Text a runtime writes as the user's turn, such as an execution context or a compaction summary,
/// which says nothing about what the chat is for.
pub(super) fn internal_prompt(text: &str) -> bool {
    text.starts_with("Runtime-owned execution context:") || text.starts_with("<CONTEXT_SUMMARY>")
}

pub(super) fn user_request(v: &Value) -> Option<String> {
    (v["type"] == "USER_INPUT")
        .then(|| request(string(&v["content"])))
        .filter(|s| !s.is_empty())
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    serde_json::from_str::<String>(s).unwrap_or_else(|_| s.to_owned())
}

#[cfg(test)]
pub(crate) fn paths(args: &Value) -> Vec<String> {
    named_files(args)
        .into_iter()
        .filter(|p| {
            let path = Path::new(p);
            path.is_absolute() || path.has_root()
        })
        .collect()
}

/// Argument keys that name the file or folder a tool works on.
const PATH_ARG_KEYS: &[&str] = &[
    "Path",
    "TargetFile",
    "AbsolutePath",
    "DirectoryPath",
    "file_path",
    "filePath",
    "target_file",
    "path",
    "file",
];
/// Argument keys that name the folder a command runs in.
const CTX_ARG_KEYS: &[&str] = &["cwd", "workdir"];
/// Argument keys that hold a shell command; the call's other string arguments are then its input.
const CMD_ARG_KEYS: &[&str] = &["CommandLine", "command", "cmd", "script"];

/// Whether an absolute path match starts a token, so `HEAD~1` or `~~strike~~` is not taken for a home path.
fn is_path_prefix_boundary(prefix: &str) -> bool {
    prefix
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.' | '/' | '~'))
}

/// The text of a tool call's arguments that can say where it works. When the call names its file, folder or command,
/// free text such as an edit's old and new strings is left out: code that mentions a path is not work on that path.
fn path_arg_text(args: &Value) -> String {
    let Some(obj) = args.as_object() else {
        return unquote(&display_or_empty(args));
    };
    let has_cmd = CMD_ARG_KEYS.iter().any(|k| obj.contains_key(*k));
    let (mut ctx, mut cmds, mut primary) = (Vec::new(), Vec::new(), Vec::new());
    for (k, v) in obj {
        let Some(s) = v.as_str() else { continue };
        if PATH_ARG_KEYS.contains(&k.as_str()) {
            primary.push(unquote(s));
        } else if CTX_ARG_KEYS.contains(&k.as_str()) {
            ctx.push(unquote(s));
        } else if has_cmd {
            cmds.push(unquote(s));
        }
    }
    if primary.is_empty() && ctx.is_empty() && !has_cmd {
        return obj
            .values()
            .filter_map(Value::as_str)
            .map(unquote)
            .collect::<Vec<_>>()
            .join(" ");
    }
    ctx.extend(cmds);
    ctx.extend(primary);
    ctx.join(" ")
}

/// Paths named in a tool call, absolute or relative to the folder it ran in.
pub(crate) fn named_files(args: &Value) -> Vec<String> {
    let s = path_arg_text(args);
    PATHS
        .captures_iter(&s)
        .filter_map(|c| match c.name("abs").or_else(|| c.name("win")) {
            Some(m) => is_path_prefix_boundary(&s[..m.start()]).then_some(m),
            None => c.name("rel"),
        })
        .map(|m| {
            expand_tilde(
                m.as_str()
                    .trim_end_matches(['.', ',', ':', ';', ')', ']', '}', '"', '\'', '\\']),
            )
            .to_string_lossy()
            .into_owned()
        })
        .collect()
}
