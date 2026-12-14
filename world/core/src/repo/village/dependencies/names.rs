//! Community names from paths alone, with no knowledge of any repository: the
//! folder most of a community's files share, else its most connected file.
//! A name is one segment, so the label an inspector row shows is all of it.
use std::collections::{BTreeMap, BTreeSet};

/// Folders that hold most of a repository and say nothing about a community.
const WRAPPERS: [&str; 11] = [
    "src", "lib", "libs", "packages", "crates", "apps", "modules", "source", "internal", "pkg",
    "cmd",
];
/// Files that stand for the folder they sit in.
const ENTRY_STEMS: [&str; 5] = ["mod", "index", "lib", "main", "__init__"];

fn wrapper(segment: &str) -> bool {
    WRAPPERS.contains(&segment)
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// Meaningful folder segments of `folder`, nearest first.
fn ancestors(folder: &str) -> impl Iterator<Item = &str> {
    folder.rsplit('/').filter(|s| !s.is_empty() && !wrapper(s))
}

/// The deepest folder holding at least 60% of `files`, so one outlier from
/// another folder does not hide it, with trailing wrapper folders dropped.
fn majority_folder<'a>(files: &[&'a str]) -> Option<&'a str> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for file in files {
        for (i, _) in file.match_indices('/') {
            *counts.entry(&file[..i]).or_default() += 1;
        }
    }
    // Over half the files, so at most one folder qualifies at each depth.
    let (mut folder, _) = counts
        .into_iter()
        .filter(|&(_, count)| count * 5 >= files.len() * 3)
        .max_by_key(|(folder, _)| folder.matches('/').count())?;
    while wrapper(split(folder).1) {
        folder = folder.rsplit_once('/')?.0;
    }
    Some(folder)
}

/// A name and the folder whose segments can tell it apart from a namesake.
struct Candidate<'a> {
    name: &'a str,
    origin: &'a str,
}

fn folder_candidate(folder: &str) -> Candidate<'_> {
    let (origin, name) = split(folder);
    Candidate { name, origin }
}

/// A file's module stem, or for `mod.rs` and kin its nearest meaningful folder.
fn module_candidate(path: &str) -> Candidate<'_> {
    let (folder, base) = split(path);
    let stem = match base.rfind('.') {
        Some(dot) if dot > 0 => &base[..dot],
        _ => base,
    };
    if ENTRY_STEMS.contains(&stem) {
        let mut folder = folder;
        while !folder.is_empty() {
            let (parent, name) = split(folder);
            if !wrapper(name) {
                return Candidate {
                    name,
                    origin: parent,
                };
            }
            folder = parent;
        }
    }
    Candidate {
        name: stem,
        origin: folder,
    }
}

pub(super) struct Names {
    /// Every key already in the tree: file paths, folder groups and names given.
    used: BTreeSet<String>,
    /// The origin folder of each plain name given to a community.
    claims: BTreeMap<String, String>,
}

impl Names {
    pub(super) fn new(reserved: impl IntoIterator<Item = String>) -> Self {
        Self {
            used: reserved.into_iter().collect(),
            claims: BTreeMap::new(),
        }
    }

    /// Name a community from its visible `files` and its files ordered by how
    /// many members each imports or is imported by. The majority folder comes
    /// first, then the most connected file's module. A taken name is qualified
    /// by the nearest ancestor its namesake does not share. A community cut
    /// from the same folder as its namesake shares every ancestor, so the next
    /// most connected file names it. Only when nothing distinguishes it does a
    /// number follow.
    pub(super) fn name(&mut self, files: &[&str], hubs: &[&str]) -> String {
        let folder = majority_folder(files);
        let candidates: Vec<_> = folder
            .map(folder_candidate)
            .into_iter()
            .chain(hubs.iter().map(|hub| module_candidate(hub)))
            .filter(|c| !c.name.is_empty())
            .collect();
        for candidate in &candidates {
            if !self.used.contains(candidate.name) {
                self.claims
                    .insert(candidate.name.into(), candidate.origin.into());
                return self.take(candidate.name.into());
            }
            let namesake = self.claims.get(candidate.name).map(String::as_str);
            let shared: BTreeSet<_> = namesake.map(ancestors).into_iter().flatten().collect();
            for segment in ancestors(candidate.origin) {
                let qualified = format!("{} ({segment})", candidate.name);
                if segment != candidate.name
                    && !shared.contains(segment)
                    && !self.used.contains(&qualified)
                {
                    return self.take(qualified);
                }
            }
        }
        let base = candidates.first().map_or("group", |c| c.name);
        let mut n = 2;
        while self.used.contains(&format!("{base} ({n})")) {
            n += 1;
        }
        self.take(format!("{base} ({n})"))
    }

    fn take(&mut self, name: String) -> String {
        self.used.insert(name.clone());
        name
    }
}

#[cfg(test)]
mod tests {
    use super::Names;

    #[test]
    fn community_names_qualify_namesakes_and_avoid_numbers_while_anything_distinguishes() {
        let mut names = Names::new(["docs".to_string(), "src/feature/a.ts".to_string()]);
        let feature = ["src/feature/a.ts", "src/feature/b.ts", "src/other/c.ts"];
        assert_eq!(names.name(&feature, &["src/feature/b.ts"]), "feature");
        // Cut from the same folder: ancestors cannot tell them apart, its hub can.
        assert_eq!(
            names.name(
                &["src/feature/d.ts", "src/feature/e.ts"],
                &["src/feature/e.ts"]
            ),
            "e"
        );
        assert_eq!(
            names.name(
                &["src/cli/runner.ts", "x/a.ts", "y/b.ts"],
                &["src/cli/runner.ts"]
            ),
            "runner"
        );
        assert_eq!(
            names.name(
                &["src/cloud/runner.ts", "x/a.ts", "y/b.ts"],
                &["src/cloud/runner.ts"]
            ),
            "runner (cloud)"
        );
        assert_eq!(
            names.name(
                &["crates/core/src/lib.rs", "a/x.rs", "b/y.rs"],
                &["crates/core/src/lib.rs"]
            ),
            "core",
            "an entry file reads as its nearest meaningful folder"
        );
        assert_eq!(names.name(&["docs/a.md", "docs/b.md"], &["docs/b.md"]), "b");
        assert_eq!(
            names.name(&["q/x.ts", "r/y.ts", "s/z.ts"], &["q/x.ts"]),
            "x"
        );
        assert_eq!(
            names.name(&["t/x.ts", "u/y.ts", "v/z.ts"], &["q/x.ts"]),
            "x (2)"
        );
    }
}
