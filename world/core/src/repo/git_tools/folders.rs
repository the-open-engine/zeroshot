//! Repository folder and path boundary matching for tool commands and summaries.

pub(crate) fn is_ignored_segment(seg: &str) -> bool {
    matches!(
        seg,
        ".git"
            | "target"
            | "node_modules"
            | "dist"
            | ".zeroshot"
            | "__pycache__"
            | ".venv"
            | ".next"
    )
}

pub(crate) fn is_ignored_work_path(rel: &str) -> bool {
    rel.split(['/', '\\']).any(is_ignored_segment)
}

pub(crate) fn is_boundary_char(c: char) -> bool {
    c.is_whitespace() || "\"'`([,;".contains(c)
}

fn token_clean(rest: &str) -> &str {
    let end = |c: char| c.is_whitespace() || "\"'`;|&)]}\\".contains(c);
    rest.split(end).next().unwrap_or("")
}

fn match_under_prefix(text: &str, root: &str, folder_names: &[String]) -> Option<String> {
    let prefix = format!("{}/", root.trim_end_matches('/'));
    text.match_indices(&prefix)
        .filter(|(idx, _)| {
            *idx == 0
                || text[..*idx]
                    .chars()
                    .next_back()
                    .is_some_and(is_boundary_char)
        })
        .filter_map(|(idx, _)| {
            let tok = token_clean(&text[idx + prefix.len()..]);
            if is_ignored_work_path(tok) {
                return None;
            }
            let top = tok.split('/').next()?;
            folder_names.iter().find(|n| n.as_str() == top).cloned()
        })
        .last()
}

pub(crate) fn match_folder_under_root(
    text: &str,
    root: &str,
    folder_names: &[String],
) -> Option<String> {
    match_under_prefix(text, root, folder_names).or_else(|| {
        if let Some(stripped) = root.strip_prefix("/private") {
            match_under_prefix(text, stripped, folder_names)
        } else if root.starts_with("/var/") || root.starts_with("/tmp/") {
            match_under_prefix(text, &format!("/private{root}"), folder_names)
        } else {
            None
        }
    })
}

pub(crate) fn is_relative_boundary(prefix: &str) -> bool {
    let trimmed = prefix.strip_suffix("./").unwrap_or(prefix);
    trimmed.chars().next_back().is_none_or(is_boundary_char)
}

fn is_plausible_rel_folder_token(
    tok: &str,
    name: &str,
    dot_prefixed: bool,
    whole_text: bool,
) -> bool {
    if is_ignored_work_path(tok) {
        return false;
    }
    let Some(rest) = tok.strip_prefix(name).and_then(|s| s.strip_prefix('/')) else {
        return false;
    };
    whole_text || dot_prefixed || rest.is_empty() || rest.contains('/') || rest.contains('.')
}

pub fn match_folder(
    text: Option<&str>,
    checkout: Option<&str>,
    folder_names: &[String],
) -> Option<String> {
    let text = text?;
    if let Some(root) = checkout.filter(|p| !p.is_empty())
        && let Some(hit) = match_folder_under_root(text, root, folder_names)
    {
        return Some(hit);
    }
    let trimmed = text.trim();
    folder_names
        .iter()
        .filter_map(|name| {
            let needle = format!("{name}/");
            text.match_indices(&needle)
                .filter(|(idx, _)| {
                    let prefix = &text[..*idx];
                    let tok = token_clean(&text[*idx..]);
                    is_relative_boundary(prefix)
                        && is_plausible_rel_folder_token(
                            tok,
                            name,
                            prefix.ends_with("./"),
                            tok == trimmed,
                        )
                })
                .last()
                .map(|(idx, _)| (idx, name))
        })
        .max_by_key(|(idx, _)| *idx)
        .map(|(_, name)| name.clone())
}
