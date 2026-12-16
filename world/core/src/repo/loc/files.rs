use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead;
use std::path::Path;
use std::time::Duration;

use super::count_bytes;
use crate::host::{self, run_strings};
use crate::repo::git_tools::git_text;

#[derive(Default, Debug)]
pub struct Attributes {
    pub excluded: BTreeSet<String>,
    pub docs: BTreeSet<String>,
}

/// One `git check-attr` reads every path. Stdin and stdout stream through
/// separate threads, so a long history cannot fill a pipe and stall, and a
/// replay no longer starts a git process for every 4 KB of paths.
fn attr_batch(root: &str, reference: Option<&str>, input: &[u8]) -> Option<Attributes> {
    let mut args = run_strings(&["git", "-C", root, "check-attr"]);
    if let Some(reference) = reference {
        args.extend(run_strings(&["--source", reference]));
    }
    args.extend(run_strings(&[
        "--stdin",
        "-z",
        "linguist-generated",
        "linguist-vendored",
        "linguist-documentation",
    ]));
    host::read_pipeline(&args, input, Duration::from_secs(120), |mut reader| {
        let mut rules = Attributes::default();
        let mut triple: [Vec<u8>; 3] = Default::default();
        loop {
            for field in &mut triple {
                field.clear();
                if reader.read_until(0, field).ok()? == 0 {
                    return Some(rules);
                }
                if field.last() == Some(&0) {
                    field.pop();
                }
            }
            if matches!(triple[2].as_slice(), b"true" | b"set") {
                let dest = if triple[1] == b"linguist-documentation" {
                    &mut rules.docs
                } else {
                    &mut rules.excluded
                };
                dest.insert(String::from_utf8_lossy(&triple[0]).into_owned());
            }
        }
    })
}

pub fn gitattributes_rules(root: &str, tracked: &[String], reference: Option<&str>) -> Attributes {
    let has_rules = tracked
        .iter()
        .any(|p| p == ".gitattributes" || p.ends_with("/.gitattributes"));
    if !(has_rules || reference.is_none() && Path::new(root).join(".gitattributes").exists()) {
        return Attributes::default();
    }
    selected_attributes(root, tracked, reference)
}

pub(crate) fn selected_attributes(
    root: &str,
    tracked: &[String],
    reference: Option<&str>,
) -> Attributes {
    if tracked.is_empty() {
        return Attributes::default();
    }
    let mut input = Vec::with_capacity(tracked.iter().map(|p| p.len() + 1).sum());
    for path in tracked {
        input.extend(path.as_bytes());
        input.push(0);
    }
    attr_batch(root, reference, &input)
        .or_else(|| reference.and_then(|_| attr_batch(root, None, &input)))
        .unwrap_or_default()
}

pub(super) fn tree(root: &str, reference: &str) -> Option<Vec<(String, String)>> {
    let raw = git_text(root, &["ls-tree", "-r", "-z", reference], 15)?;
    Some(
        raw.split('\0')
            .filter_map(|entry| {
                let (meta, path) = entry.split_once('\t')?;
                let mut parts = meta.split_whitespace();
                if !parts.next()?.starts_with("100") || parts.next()? != "blob" {
                    return None;
                }
                Some((path.to_owned(), parts.next()?.to_owned()))
            })
            .collect(),
    )
}

/// Reads one `cat-file --batch` record; `None` ends the stream.
fn next_blob(
    reader: &mut impl BufRead,
    header: &mut String,
    data: &mut Vec<u8>,
) -> Option<(String, Option<i64>)> {
    header.clear();
    if reader.read_line(header).ok()? == 0 {
        return None;
    }
    let mut fields = header.split_whitespace();
    let oid = fields.next()?.to_owned();
    let kind = fields.next()?;
    let Some(size) = fields.next() else {
        return Some((oid, None)); // `missing` carries no body.
    };
    data.resize(size.parse::<usize>().ok()? + 1, 0);
    reader.read_exact(data).ok()?;
    if data.pop() != Some(b'\n') {
        return None;
    }
    Some((oid, (kind == "blob").then(|| count_bytes(data)).flatten()))
}

/// Line counts for blobs through one streamed `git cat-file --batch`, instead
/// of a git process for every 60 objects.
pub(super) fn blob_lines(root: &str, oids: BTreeSet<&str>) -> Option<BTreeMap<String, i64>> {
    if oids.is_empty() {
        return Some(BTreeMap::new());
    }
    let mut input = Vec::new();
    for oid in &oids {
        input.extend(oid.as_bytes());
        input.push(b'\n');
    }
    let command = run_strings(&["git", "-C", root, "cat-file", "--batch"]);
    host::read_pipeline(&command, &input, Duration::from_secs(120), |mut reader| {
        let mut counts = BTreeMap::new();
        let (mut header, mut data) = (String::new(), Vec::new());
        for _ in &oids {
            let (oid, lines) = next_blob(&mut reader, &mut header, &mut data)?;
            if let Some(n) = lines {
                counts.insert(oid, n);
            }
        }
        Some(counts)
    })
}
