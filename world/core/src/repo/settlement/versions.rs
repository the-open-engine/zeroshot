//! Version captions for local MP4s. Only a normalized version and replay time leave this module.
use crate::repo::git_tools::git_text;
use regex::Regex;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReplayVersion {
    pub at: i64,
    pub label: String,
}

// Package names, branch names, moving tags, and arbitrary prerelease text do not
// identify a repository-wide version suitable for showing in a public video.
static VERSION: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let n = "(?:0|[1-9][0-9]*)";
    Regex::new(&format!(
        r"^v?({n}\.{n}\.{n}(?:-(?:alpha|beta|rc)(?:\.{n})?)?)$"
    ))
    .ok()
});

type Tags<'a> = BTreeMap<&'a str, BTreeSet<String>>;

fn candidates(raw: &str) -> Tags<'_> {
    let mut tags = Tags::new();
    let Some(pattern) = VERSION.as_ref() else {
        return tags;
    };
    for row in raw.lines() {
        let mut fields = row.split('\t');
        let (Some(name), Some(object), Some(peeled)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if name.len() > 23 {
            continue;
        }
        let Some(version) = pattern.captures(name) else {
            continue;
        };
        let sha = if peeled.is_empty() { object } else { peeled };
        tags.entry(sha)
            .or_default()
            .insert(format!("v{}", &version[1]));
    }
    tags
}

// Walk the first-parent chain within the same topological traversal the replay
// uses. Side branches contribute to its clock, but cannot set its version.
fn schedule(mut tags: Tags<'_>, head: &str, log: &str) -> Option<Vec<ReplayVersion>> {
    let mut next = head;
    let mut selected = BTreeMap::new();
    for line in log.lines() {
        let mut fields = line.split('\t');
        let sha = fields.next()?;
        if sha != next {
            continue;
        }
        if let Some(mut names) = tags.remove(sha)
            && names.len() == 1
        {
            selected.insert(sha, names.pop_first()?);
        }
        next = fields.next()?.split(' ').next()?;
        if next.is_empty() {
            break;
        }
    }
    let mut clock = i64::MIN;
    let mut versions: Vec<ReplayVersion> = Vec::new();
    for line in log.lines().rev() {
        let (sha, rest) = line.split_once('\t')?;
        let (_, author) = rest.split_once('\t')?;
        clock = super::history::advance_clock(clock, author.parse().ok()?);
        // Date the tagged code on the replay clock, not the publication of a package.
        if let Some(label) = selected.remove(sha) {
            versions.push(ReplayVersion {
                at: clock.checked_mul(1000)?,
                label,
            });
        }
    }
    Some(versions)
}

/// Optional decoration. Missing tags, unavailable history or Git errors leave the date alone.
pub fn replay_versions(root: &str, head: &str) -> Option<Vec<ReplayVersion>> {
    if !matches!(head.len(), 40 | 64) || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let raw = git_text(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:strip=2)%09%(objectname)%09%(*objectname)",
            "refs/tags/",
        ],
        10,
    )?;
    let tags = candidates(&raw);
    if tags.is_empty() {
        return None;
    }
    let log = git_text(
        root,
        &[
            "log",
            "--topo-order",
            "--format=%H%x09%P%x09%at",
            head,
            "--",
        ],
        30,
    )?;
    schedule(tags, head, &log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_candidates_are_conservative_and_preserve_prereleases() {
        let refs = "nightly\ta\t\n@pkg/core@1.2.3\tb\t\nv01.2.3\tc\t\nv2.0.0.alpha.1\td\t\n1.2.3-secret\te\t\nv1.2.3+private\tf\t\nv1.0.0\tg\t\n1.0.0\tg\t\nv2.0.0-alpha.2\ttag\th\n";
        let tags = candidates(refs);
        assert_eq!(tags.len(), 2);
        assert_eq!(tags["g"].len(), 1);
        assert!(tags["h"].contains("v2.0.0-alpha.2"));
    }

    #[test]
    fn first_parent_versions_follow_replay_time_and_skip_ambiguous_commits() {
        let tags =
            candidates("v1.0.0\ta\t\nv2.0.0\tb\t\nv3.0.0\tb\t\nv4.0.0\tc\t\n5.0.0\tannotated\td\n");
        let history = "d\tb c\t80\nc\ta\t110\nb\ta\t90\na\t\t100\n";
        let versions = schedule(tags, "d", history).unwrap();
        assert_eq!(
            versions,
            vec![
                ReplayVersion {
                    at: 100_000,
                    label: "v1.0.0".into()
                },
                ReplayVersion {
                    at: 111_000,
                    label: "v5.0.0".into()
                }
            ]
        );
    }
}
