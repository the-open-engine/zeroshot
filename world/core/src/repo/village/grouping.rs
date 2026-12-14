//! A grouping owns tree membership and missing-path lookup. Layout only places
//! the supplied tree; group names and file paths need not share a prefix.
pub use super::history::{Parcel, Parcels};
use std::collections::BTreeMap;

/// Names are stable, unique keys within a tree. Each parcel belongs to one
/// `files` list or one `file` slot. A group's own file contributes to its
/// aggregate metrics and remains addressable by file path.
#[derive(Default)]
pub struct Group {
    /// Retain this boundary even when it contains only one child group.
    pub keep: bool,
    /// The name is a label, not a folder: agents and directory actions must
    /// not treat it as a path.
    pub cluster: bool,
    pub name: String,
    pub groups: Vec<Group>,
    pub files: Vec<(String, Parcel)>,
    pub file: Option<(String, Parcel)>,
}

pub trait Grouping: Send + Sync {
    fn name(&self) -> &'static str;
    fn tree(&self, parcels: Parcels) -> Group;
    /// An absent path may fall back to another key. Each step must get closer
    /// to the root. Exact file and group addresses always take precedence.
    fn fallback<'a>(&self, _path: &'a str) -> Option<&'a str> {
        None
    }
}

pub struct Folders;
pub static FOLDERS: Folders = Folders;

#[derive(Default)]
struct Directory {
    dirs: BTreeMap<String, Directory>,
    files: Vec<(String, Parcel)>,
}
impl Directory {
    fn group(self, name: String) -> Group {
        Group {
            keep: false,
            cluster: false,
            name,
            groups: self
                .dirs
                .into_iter()
                .map(|(name, dir)| dir.group(name))
                .collect(),
            files: self.files,
            file: None,
        }
    }
}
impl Grouping for Folders {
    fn name(&self) -> &'static str {
        "folders"
    }
    fn tree(&self, parcels: Parcels) -> Group {
        let mut root = Directory::default();
        for (path, parcel) in parcels {
            let mut dir = &mut root;
            for (i, _) in path.match_indices('/') {
                dir = dir.dirs.entry(path[..i].to_owned()).or_default();
            }
            dir.files.push((path, parcel));
        }
        root.group(String::new())
    }
    fn fallback<'a>(&self, path: &'a str) -> Option<&'a str> {
        path.rsplit_once('/').map(|p| p.0)
    }
}

pub fn named(name: Option<&str>) -> Option<std::sync::Arc<dyn Grouping>> {
    match name.unwrap_or("folders") {
        "folders" => Some(std::sync::Arc::new(Folders)),
        _ => None,
    }
}

pub(super) fn version(grouping: &dyn Grouping, version: String) -> String {
    if grouping.name() == "folders" {
        version
    } else {
        format!("{version}-{}", grouping.name())
    }
}
