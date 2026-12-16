//! Local timestamped facts, sampled off the request path and bounded per repository.
mod files;
#[cfg(test)]
mod tests;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub const MAX_LINE: usize = 16 * 1024;
const CAP: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub id: String,
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub kind: String,
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub repo: String,
    #[schemars(extend("format" = "date-time"))]
    pub at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "MarkerSeverity::is_info")]
    pub severity: MarkerSeverity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub attached_to: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
    #[serde(skip)]
    revision: u64,
    #[serde(skip)]
    file_line: u64,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MarkerSeverity {
    #[default]
    Info,
    Ok,
    Warn,
    Error,
}
impl MarkerSeverity {
    fn is_info(&self) -> bool {
        *self == Self::Info
    }
}
fn stamp(s: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(s, &Rfc3339).ok()
}

pub fn parse(bytes: &[u8]) -> Option<Marker> {
    if bytes.len() > MAX_LINE {
        return None;
    }
    let mut m: Marker = serde_json::from_slice(bytes).ok()?;
    if [&m.id, &m.kind, &m.repo]
        .iter()
        .any(|s| s.trim().is_empty())
    {
        return None;
    }
    let at = stamp(&m.at)?;
    if m.until
        .as_deref()
        .is_some_and(|s| stamp(s).is_none_or(|end| end < at))
    {
        return None;
    }
    normalize_location(&mut m)?;
    Some(m)
}

fn normalize_location(m: &mut Marker) -> Option<()> {
    if m.path.starts_with('/') || m.path.contains('\\') || m.path.split('/').any(|p| p == "..") {
        return None;
    }
    m.path = m
        .path
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect::<Vec<_>>()
        .join("/");
    if m.url
        .as_ref()
        .is_some_and(|s| !(s.starts_with("https://") || s.starts_with("http://")))
    {
        return None;
    }
    Some(())
}

/// Resolution uses only already-discovered identities. Never scan or execute in a request.
fn resolve(m: &mut Marker, factories: &[Value]) -> bool {
    let canonical = Path::new(&m.repo)
        .is_absolute()
        .then(|| std::fs::canonicalize(&m.repo).ok())
        .flatten();
    let found = factories.iter().find(|f| {
        f["repoId"].as_str() == Some(&m.repo)
            || ["repoRoot", "checkoutRoot"].iter().any(|key| {
                Path::new(&m.repo).is_absolute()
                    && f[*key].as_str().is_some_and(|p| {
                        Path::new(p) == Path::new(&m.repo)
                            || canonical.as_deref() == Some(Path::new(p))
                    })
            })
    });
    let Some(f) = found else {
        return false;
    };
    m.repo_id = f["repoId"].as_str().unwrap_or(&m.repo).into();
    m.attached_to = f["factory"].as_str().unwrap_or_default().into();
    true
}

#[derive(Default, Clone)]
struct Batch {
    markers: BTreeMap<String, Marker>,
    skipped: usize,
    unmatched: usize,
    lines: u64,
}
impl Batch {
    fn insert(&mut self, marker: Marker) {
        let repo = marker.repo_id.clone();
        self.markers.insert(marker.id.clone(), marker);
        let mut same: Vec<_> = self
            .markers
            .values()
            .filter(|m| m.repo_id == repo)
            .collect();
        if same.len() <= CAP {
            return;
        }
        same.sort_by_key(|m| (stamp(&m.at), &m.id));
        let oldest = same[0].id.clone();
        self.markers.remove(&oldest);
        self.skipped += 1;
    }
    fn read_line(&mut self, bytes: &[u8], source: &str, factories: &[Value]) {
        self.lines += 1;
        let Some(mut m) = parse(bytes) else {
            self.skipped += 1;
            return;
        };
        if !resolve(&mut m, factories) {
            self.unmatched += 1;
            return;
        }
        m.source = source.into();
        m.file_line = self.lines;
        self.insert(m);
    }
}

#[derive(Default)]
pub struct Markers {
    files: BTreeMap<std::path::PathBuf, files::CachedFile>,
    pushed: Batch,
    factories: Vec<Value>,
    revision: u64,
}
impl Markers {
    pub fn sample(&mut self, directory: &Path, factories: &[Value]) -> bool {
        // Only identity changes invalidate file resolution, not hydration or activity updates.
        let identities: Vec<_> = factories.iter().map(|f| json!({
            "factory": f["factory"], "repoId": f["repoId"], "repoRoot": f["repoRoot"], "checkoutRoot": f["checkoutRoot"]
        })).collect();
        let reroute = identities != self.factories;
        self.factories = identities;
        files::refresh(self, directory, reroute)
    }
    pub fn push(&mut self, bytes: &[u8], factories: &[Value]) -> Result<(), &'static str> {
        let mut m = parse(bytes).ok_or("invalid marker or marker exceeds 16 KiB")?;
        if !resolve(&mut m, factories) {
            return Err("unknown repository");
        }
        m.source = "POST /api/markers".into();
        self.revision += 1;
        m.revision = self.revision;
        self.pushed.insert(m);
        Ok(())
    }
    fn combined(&self) -> Batch {
        let mut batch = Batch::default();
        let mut ordered = Vec::new();
        for file in self.files.values() {
            batch.skipped += file.batch.skipped;
            batch.unmatched += file.batch.unmatched;
            ordered.extend(file.batch.markers.values().map(|m| (m.revision, m)));
        }
        batch.skipped += self.pushed.skipped;
        ordered.extend(self.pushed.markers.values().map(|m| (m.revision, m)));
        ordered.sort_by_key(|(revision, _)| *revision);
        for (_, marker) in ordered {
            batch.insert(marker.clone());
        }
        batch
    }
    pub fn apply(&self, data: &mut Value) {
        let batch = self.combined();
        data["markerDiagnostics"] = json!({"skipped": batch.skipped, "unmatched": batch.unmatched});
        data["markers"] = json!(batch.markers.values().collect::<Vec<_>>());
    }
    pub(crate) fn apply_typed(&self, data: &mut crate::world::schema::SnapshotData) {
        let batch = self.combined();
        data.marker_diagnostics = Some(crate::world::schema::SnapshotDataMarkerDiagnostics {
            skipped: batch.skipped as i64,
            unmatched: batch.unmatched as i64,
            ..Default::default()
        });
        data.markers = Some(batch.markers.into_values().collect());
    }
    pub(crate) fn sample_typed(
        &mut self,
        directory: &Path,
        factories: &[crate::world::schema::Factory],
    ) {
        let identities: Vec<_> = factories.iter().map(|f| json!({"factory":f.factory, "repoId":f.repo_id, "repoRoot":f.repo_root, "checkoutRoot":f.checkout_root})).collect();
        self.sample(directory, &identities);
    }
}
