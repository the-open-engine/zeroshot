//! What a file may be called, and which words in another file count as calling it.
//!
//! A path or a file name with its extension names a file from anywhere. A bare module name only
//! counts where the text says it is one: after an import word or inside a `::` or dotted import
//! path, and only for a file in the same language. A word that merely matches a file's stem is
//! not a reference, so `time` in prose or as a variable never points at `time.ts`.
use std::collections::{BTreeMap, BTreeSet};

/// Marks a module name, which lives apart from path keys so plain words cannot reach it.
const MODULE: char = '@';
const IMPORT_WORDS: [&str; 10] = [
    "import",
    "from",
    "mod",
    "use",
    "require",
    "require_relative",
    "include",
    "using",
    "alias",
    "load",
];
const MAX_TOKENS: usize = 16_384;
const MAX_SEGMENTS: usize = 8;

pub fn allowed(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    super::super::loc::village_path(path)
        && !(name.ends_with(".lock") || name.ends_with("-lock.json") || name == "pnpm-lock.yaml")
        && !name.starts_with("changelog")
}

pub fn hub(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    name.starts_with("readme") || name == "codeowners" || root_manifest(path, &name)
}
fn root_manifest(path: &str, name: &str) -> bool {
    !path.contains('/')
        && matches!(
            name,
            "cargo.toml"
                | "package.json"
                | "pyproject.toml"
                | "go.mod"
                | "pom.xml"
                | "gemfile"
                | "makefile"
                | "cmakelists.txt"
        )
}
fn stem(path: &str) -> &str {
    let name_at = path.rfind('/').map_or(0, |i| i + 1);
    path[name_at..]
        .rfind('.')
        .map_or(path, |dot| &path[..name_at + dot])
}
fn extension(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}
/// A file that stands for its folder, so the folder's name is the module's name.
fn folder_module(name: &str) -> bool {
    matches!(name, "index" | "mod" | "__init__")
}
fn generic(name: &str) -> bool {
    folder_module(name) || matches!(name, "main" | "lib")
}
pub fn keys(path: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let parts: Vec<_> = path.split('/').collect();
    for start in 0..parts.len().saturating_sub(1) {
        let suffix = parts[start..].join("/");
        out.insert(stem(&suffix).into());
        out.insert(suffix);
    }
    let file = parts.last().copied().unwrap_or(path);
    let name = stem(file);
    if file.contains('.') {
        out.insert(file.into());
    }
    if folder_module(name) {
        let folder = &parts[..parts.len() - 1];
        for start in 0..folder.len() {
            out.insert(folder[start..].join("/"));
        }
        if let Some(parent) = folder.last() {
            out.insert(format!("{MODULE}{parent}"));
        }
    } else if name.len() >= 2 && !generic(name) {
        out.insert(format!("{MODULE}{name}"));
    }
    out.insert(path.into());
    out
}

#[derive(Default)]
pub struct Paths(pub BTreeMap<String, BTreeSet<String>>);
impl Paths {
    pub fn change(&mut self, path: &str, add: bool) -> BTreeSet<String> {
        let keys = keys(path);
        for key in &keys {
            let values = self.0.entry(key.clone()).or_default();
            if add {
                values.insert(path.into());
            } else {
                values.remove(path);
            }
            if values.is_empty() {
                self.0.remove(key);
            }
        }
        keys
    }
    fn unique(&self, key: &str) -> Option<String> {
        let values = self.0.get(key)?;
        values.first().filter(|_| values.len() == 1).cloned()
    }
    fn local(&self, source: &str, token: &str) -> Option<String> {
        let local = relative(source, token)?;
        if self
            .0
            .get(&local)
            .is_some_and(|values| values.contains(&local))
        {
            return Some(local);
        }
        self.unique(&local)
    }
    fn path(&self, source: &str, token: &str) -> Option<String> {
        self.local(source, token).or_else(|| self.unique(token))
    }
    pub fn resolve(&self, source: &str, token: &str) -> Option<String> {
        let Some(module) = token.strip_prefix(MODULE) else {
            return self
                .path(source, token)
                .or_else(|| self.path(source, extensionless(token)?));
        };
        let found = self.local(source, module).or_else(|| {
            if module.contains('/') {
                self.unique(module)
            } else {
                self.unique(token)
            }
        })?;
        (extension(&found) == extension(source)).then_some(found)
    }
}
/// A path written with another extension than the file has: `./camera.js` imports `camera.ts`.
fn extensionless(token: &str) -> Option<&str> {
    let (folder, name) = token.rsplit_once('/')?;
    let dot = name.rfind('.').filter(|at| *at > 0)?;
    Some(&token[..folder.len() + 1 + dot])
}
/// Every key `resolve` may look up for this token, so a path change finds the sources it affects.
pub fn lookups(source: &str, token: &str) -> impl Iterator<Item = String> {
    let plain = token.strip_prefix(MODULE).unwrap_or(token);
    let bare = extensionless(plain);
    [
        Some(token.to_string()),
        Some(plain.to_string()),
        relative(source, plain),
        bare.map(str::to_string),
        bare.and_then(|bare| relative(source, bare)),
    ]
    .into_iter()
    .flatten()
}
pub fn relative(source: &str, token: &str) -> Option<String> {
    let mut parts: Vec<_> = source.split('/').collect();
    parts.pop();
    for part in token.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn identifier(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}
/// Every run of neighbouring segments in a module path: `a::b::c` may name `a/b`, `b/c` or `c`.
fn modules<'a>(segments: impl Iterator<Item = &'a str>, out: &mut BTreeSet<String>) {
    let segments: Vec<_> = segments
        .filter(|s| identifier(s))
        .take(MAX_SEGMENTS)
        .collect();
    for start in 0..segments.len() {
        for end in start + 1..=segments.len() {
            out.insert(format!("{MODULE}{}", segments[start..end].join("/")));
        }
    }
}
/// The name that follows an import word: `mod scan;`, `import utils`, `from app.models import x`.
fn imported(line: &str, out: &mut BTreeSet<String>) {
    let mut words = line.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let Some(next) = words.peek() else { break };
        if !IMPORT_WORDS.contains(&word) {
            continue;
        }
        let name = next.trim_matches(|c: char| "'\"`;,(){}<>".contains(c));
        if identifier(name) {
            out.insert(format!("{MODULE}{name}"));
        } else if name.contains('.') && name.split('.').all(identifier) {
            modules(name.split('.'), out);
        }
    }
}
/// A path, a file name, or a `::` module path. Any other word names nothing.
fn named(raw: &str, out: &mut BTreeSet<String>) {
    if raw.len() < 2 || raw.len() > 240 {
        return;
    }
    if raw.contains("::") {
        modules(raw.split("::"), out);
        return;
    }
    for part in raw.split(':') {
        let part = part.trim_end_matches('.');
        if part.len() >= 2 && (part.contains('/') || part.contains('.') || part.contains('\\')) {
            out.insert(part.replace('\\', "/"));
        }
    }
}
pub fn tokens(bytes: &[u8]) -> BTreeSet<String> {
    if bytes.len() > 512 * 1024 || bytes.contains(&0) {
        return BTreeSet::new();
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return BTreeSet::new();
    };
    let mut out = BTreeSet::new();
    for line in text.lines() {
        if out.len() >= MAX_TOKENS {
            break;
        }
        imported(line, &mut out);
        for raw in line.split(|c: char| !(c.is_alphanumeric() || "_./-\\:".contains(c))) {
            named(raw, &mut out);
        }
    }
    out
}
