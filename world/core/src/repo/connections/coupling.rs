//! Bounded, NUL-delimited streaming history. Scores use independent file frequencies.
use super::{Edge, keys};
use crate::host;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::BufRead,
    time::Duration,
};

pub const HALF_LIFE: f64 = 180.0 * 86_400_000.0;
pub const WINDOW: i64 = 730 * 86_400_000;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Commit {
    pub at: i64,
    pub files: Vec<String>,
}

fn finish(out: &mut Vec<Commit>, at: i64, files: &mut BTreeSet<String>) {
    if !files.is_empty() && files.len() <= 30 {
        out.push(Commit {
            at,
            files: files
                .iter()
                .filter(|p| keys::allowed(p) && !keys::hub(p))
                .cloned()
                .collect(),
        });
    }
    files.clear();
}
fn parse(reader: impl BufRead) -> Option<Vec<Commit>> {
    let mut out = vec![];
    let mut at = 0;
    let mut files = BTreeSet::new();
    let mut timestamp = false;
    for raw in reader.split(0) {
        let raw = raw.ok()?;
        let field = std::str::from_utf8(&raw).ok()?.trim_start_matches('\n');
        if timestamp {
            at = field.parse::<i64>().ok()? * 1000;
            timestamp = false;
        } else if field == "@commit" {
            finish(&mut out, at, &mut files);
            timestamp = true;
        } else if !field.is_empty() && files.len() <= 30 {
            files.insert(field.to_owned());
        }
    }
    finish(&mut out, at, &mut files);
    Some(out)
}
pub fn read(root: &str, head: &str) -> Vec<Commit> {
    if super::super::git_tools::git_text(root, &["rev-parse", "--is-shallow-repository"], 5)
        .is_some_and(|v| v.trim() == "true")
    {
        return vec![];
    }
    let args = host::run_strings(&[
        "git",
        "-C",
        root,
        "log",
        "-1500",
        "--no-renames",
        "--no-merges",
        "--name-only",
        "-z",
        "--format=%x00@commit%x00%ct%x00",
        head,
    ]);
    host::read_pipeline(&args, &[], Duration::from_secs(30), parse).unwrap_or_default()
}

pub fn scores(commits: &[Commit], epoch: i64) -> Vec<Edge> {
    let mut freq = BTreeMap::<&str, f64>::new();
    let mut pairs = BTreeMap::<(&str, &str), (f64, usize)>::new();
    for c in commits
        .iter()
        .filter(|c| c.at <= epoch && c.at >= epoch - WINDOW)
    {
        let decay = 2f64.powf(-((epoch - c.at) as f64) / HALF_LIFE);
        accumulate(c, decay, &mut freq, &mut pairs);
    }
    pairs
        .into_iter()
        .filter(|(_, (_, n))| *n >= 3)
        .map(|((a, b), (weight, n))| Edge {
            source: a.into(),
            target: b.into(),
            channel: "co_change".into(),
            score: (weight / (freq[a] * freq[b]).sqrt()).min(1.0),
            support: n,
        })
        .collect()
}
fn accumulate<'a>(
    c: &'a Commit,
    weight: f64,
    freq: &mut BTreeMap<&'a str, f64>,
    pairs: &mut BTreeMap<(&'a str, &'a str), (f64, usize)>,
) {
    for file in &c.files {
        *freq.entry(file).or_default() += weight;
    }
    // At most C(30,2) = 435 pairs per accepted commit.
    for (i, a) in c.files.iter().enumerate() {
        for b in c.files.iter().skip(i + 1) {
            let key = if a < b {
                (a.as_str(), b.as_str())
            } else {
                (b.as_str(), a.as_str())
            };
            let pair = pairs.entry(key).or_default();
            pair.0 += weight;
            pair.1 += 1;
        }
    }
}
