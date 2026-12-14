//! One local path matcher and identity capture for open handles and historical discovery.
use super::Transcript;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocatedTranscript {
    pub path: PathBuf,
    /// Encoded project directory captured at the descriptor's {cwd} component.
    pub cwd: Option<String>,
    /// Session captured by the descriptor, or the root-relative file stem for unkeyed globs.
    pub session: Option<String>,
}

impl AsRef<Path> for LocatedTranscript {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl LocatedTranscript {
    fn finish(mut self, root: &Path) -> Self {
        self.session = self.session.or_else(|| {
            self.path
                .strip_prefix(root)
                .unwrap_or(&self.path)
                .with_extension("")
                .to_str()
                .map(str::to_owned)
        });
        self
    }
}

impl Transcript {
    pub fn root(&self, home: &Path) -> PathBuf {
        std::env::var_os(&self.root_env)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.resolve(home, &self.root))
    }
    pub fn resolve(&self, home: &Path, path: &str) -> PathBuf {
        home.join(path.strip_prefix("~/").unwrap_or(path))
    }
    pub fn glob_pattern(&self) -> String {
        self.pattern
            .replace("{session}", "*")
            .replace("{cwd}", "*")
            .replace("{pid}", "*")
    }
    pub fn session_path(&self, home: &Path, session: &str, cwd_key: &str) -> PathBuf {
        self.root(home).join(
            self.pattern
                .replace("{session}", session)
                .replace("{cwd}", cwd_key),
        )
    }
    pub fn paths(&self, home: &Path) -> Vec<PathBuf> {
        self.scoped_paths(home, |_| true)
            .into_iter()
            .map(|p| p.path)
            .collect()
    }
    /// Scope at the cwd component before descending, regardless of its depth in the pattern.
    pub fn scoped_paths(
        &self,
        home: &Path,
        allow: impl Fn(&str) -> bool,
    ) -> Vec<LocatedTranscript> {
        self.locations(self.root(home), allow, None)
    }
    /// Match one known file without enumerating sibling directories.
    pub fn locate(&self, home: &Path, path: &Path) -> Option<LocatedTranscript> {
        let root = self.root(home);
        let mut found = self.locations(root.clone(), |_| true, Some(path));
        if found.is_empty() {
            let canonical_root = root.canonicalize().ok()?;
            let canonical_path = path.canonicalize().ok()?;
            found = self.locations(canonical_root, |_| true, Some(&canonical_path));
        }
        let mut location = found.into_iter().next()?;
        location.path = path.to_owned();
        Some(location)
    }
    pub fn unkeyed(&self, home: &Path, path: &Path) -> LocatedTranscript {
        LocatedTranscript {
            path: path.to_owned(),
            cwd: None,
            session: None,
        }
        .finish(&self.root(home))
    }
    pub fn for_session(&self, home: &Path, session: &str, cwd: &str) -> Option<LocatedTranscript> {
        self.locate(home, &self.session_path(home, session, cwd))
            .or_else(|| {
                self.scoped_paths(home, |key| cwd.is_empty() || key == cwd)
                    .into_iter()
                    .find(|p| p.session.as_deref() == Some(session))
            })
    }
    fn locations(
        &self,
        root: PathBuf,
        allow: impl Fn(&str) -> bool,
        exact: Option<&Path>,
    ) -> Vec<LocatedTranscript> {
        if self.pattern.is_empty() {
            return vec![];
        }
        let pattern = self.glob_pattern();
        let parts: Vec<_> = pattern
            .split('/')
            .map(glob::Pattern::new)
            .collect::<Result<_, _>>()
            .unwrap_or_default();
        let templates: Vec<_> = self.pattern.split('/').collect();
        let cwd_at = templates.iter().position(|part| *part == "{cwd}");
        let mut pending = vec![(
            LocatedTranscript {
                path: root.clone(),
                cwd: None,
                session: None,
            },
            0,
        )];
        let mut seen = std::collections::BTreeSet::new();
        let mut found = Vec::new();
        while let Some((path, at)) = pending.pop() {
            if !seen.insert((path.clone(), at)) {
                continue;
            }
            if at == parts.len() {
                if path.path.is_file() {
                    found.push(path.finish(&root));
                }
                continue;
            }
            for (mut child, next) in expand_pattern(&path, at, &parts[at], exact) {
                if cwd_at == Some(at) {
                    let cwd = child.path.file_name().unwrap_or_default().to_string_lossy();
                    if !allow(&cwd) {
                        continue;
                    }
                    child.cwd = Some(cwd.into_owned());
                }
                if let Some(session) = capture_session(templates[at], &child.path) {
                    child.session = Some(session);
                }
                pending.push((child, next));
            }
        }
        found.sort();
        found.dedup();
        found
    }
}

fn capture_session(template: &str, path: &Path) -> Option<String> {
    let (prefix, suffix) = template.split_once("{session}")?;
    let name = path.file_name()?.to_str()?;
    let session = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
    (!session.is_empty()).then(|| session.to_owned())
}

fn expand_pattern(
    path: &LocatedTranscript,
    at: usize,
    part: &glob::Pattern,
    exact: Option<&Path>,
) -> Vec<(LocatedTranscript, usize)> {
    let recursive = part.as_str() == "**";
    let mut next = Vec::new();
    if recursive {
        next.push((path.clone(), at + 1));
    }
    for child in local_children(&path.path, exact) {
        let step = if recursive && child.is_dir() {
            at
        } else if !recursive
            && part.matches(&child.file_name().unwrap_or_default().to_string_lossy())
        {
            at + 1
        } else {
            continue;
        };
        next.push((
            LocatedTranscript {
                path: child,
                cwd: path.cwd.clone(),
                session: path.session.clone(),
            },
            step,
        ));
    }
    next
}

fn local_children(dir: &Path, exact: Option<&Path>) -> Vec<PathBuf> {
    if crate::host::is_protected_user_path(dir) {
        return vec![];
    }
    let children = if let Some(path) = exact {
        path.strip_prefix(dir)
            .ok()
            .and_then(|p| p.components().next())
            .map(|part| dir.join(part))
            .into_iter()
            .collect()
    } else {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect::<Vec<_>>()
    };
    children
        .into_iter()
        .filter(|p| !crate::host::is_protected_user_path(p))
        .filter(|p| !(p.is_symlink() && p.is_dir()))
        .collect()
}
