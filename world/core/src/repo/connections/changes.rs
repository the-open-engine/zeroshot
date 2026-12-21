//! Git supplies changed names after the initial inventory; unchanged files are not statted.
use super::keys;
use crate::repo::{git_tools::git_text, loc};
use std::collections::BTreeSet;

pub fn dirty(root: &str) -> BTreeSet<String> {
    let raw = git_text(
        root,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        15,
    )
    .unwrap_or_default();
    let mut fields = raw.split_terminator('\0');
    let mut paths = BTreeSet::new();
    while let Some(field) = fields.next() {
        if field.len() < 4 {
            continue;
        }
        paths.insert(field[3..].into());
        if (field[..2].contains('R') || field[..2].contains('C'))
            && let Some(old) = fields.next()
        {
            paths.insert(old.into());
        }
    }
    paths
}
pub fn candidates(
    root: &str,
    old: &str,
    head: &str,
    dirty: &BTreeSet<String>,
) -> Option<Vec<String>> {
    let mut paths = dirty.clone();
    if old != head {
        let raw = git_text(
            root,
            &["diff", "--name-only", "--no-renames", "-z", old, head],
            15,
        )?;
        paths.extend(raw.split_terminator('\0').map(str::to_owned));
    }
    Some(paths.into_iter().collect())
}
pub fn inventory(root: &str) -> Vec<String> {
    let raw =
        git_text(root, &["ls-files", "-co", "--exclude-standard", "-z"], 15).unwrap_or_default();
    let mut paths: Vec<_> = raw.split_terminator('\0').map(str::to_owned).collect();
    paths.sort();
    paths.dedup();
    paths
}
pub fn eligible(root: &str, paths: &[String]) -> BTreeSet<String> {
    let rules = loc::selected_attributes(root, paths, None);
    let ignored =
        git_text(root, &["ls-files", "-ci", "--exclude-standard", "-z"], 15).unwrap_or_default();
    let ignored: BTreeSet<_> = ignored.split_terminator('\0').collect();
    paths
        .iter()
        .filter(|p| keys::allowed(p) && !keys::hub(p))
        .filter(|p| !rules.excluded.contains(*p) && !ignored.contains(p.as_str()))
        .cloned()
        .collect()
}
pub fn rules_changed(paths: &[String]) -> bool {
    paths
        .iter()
        .any(|p| matches!(p.rsplit('/').next(), Some(".gitattributes" | ".gitignore")))
}
