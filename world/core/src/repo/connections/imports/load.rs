//! Bounded graph builds through the linked opcore and immutable, versioned disk entries.
//! Worker only.
use super::wire::{ImportEdge, ImportGraph, ImportKind, ImportResponse};
use opcore::api::{DependencyGraph, DependencyKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, future::Future, path::PathBuf, pin::Pin, sync::Arc, time::Duration};
use tokio::sync::watch;

/// The linked opcore's locked version and source revision (see `build.rs`).
pub(super) const LINKED_OPCORE: &str = env!("ZW_LINKED_OPCORE");

pub(super) type Build = Pin<Box<dyn Future<Output = Result<DependencyGraph, String>>>>;
/// Builds the graph of one repository tree. Production links opcore; tests substitute a fake.
pub(super) type Source = Arc<dyn Fn(PathBuf, String) -> Build + Send + Sync>;

/// opcore captures the tree synchronously inside its first poll. Driving it on a blocking thread
/// keeps the worker free to stop waiting at the deadline or at shutdown. opcore exposes no
/// cancellation, so an abandoned build still finishes in the background at background priority.
/// On the current-thread runtime only the worker's own `block_on` drives tokio's timer and IO
/// drivers, and `Handle::block_on` here does not. That is safe while opcore's path awaits only
/// `spawn_blocking`. If opcore starts awaiting a tokio timer or socket on this path, give the worker
/// a one-worker multi-thread runtime so an abandoned build cannot stall until the next job.
pub(super) fn linked_opcore() -> Source {
    Arc::new(|repo, tree| {
        Box::pin(async move {
            let runtime = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || {
                runtime.block_on(opcore::api::dependency_graph(&repo, &tree))
            })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| format!("{error:#}"))
        })
    })
}

pub(super) struct Loader {
    pub source: Source,
    /// Part of every disk key, so a different opcore rebuilds every graph.
    pub version: String,
    pub directory: PathBuf,
    pub timeout: Duration,
}

#[derive(Deserialize, Serialize)]
struct Record {
    repository: String,
    commit: String,
    version: String,
    response: ImportResponse,
}

impl Loader {
    /// Returns `None` when shutdown interrupts the build. Nothing is then published or saved.
    pub async fn load(
        &self,
        root: &str,
        commit: &str,
        stop: &mut watch::Receiver<bool>,
    ) -> Option<ImportResponse> {
        let key = serde_json::to_vec(&(2, root, commit, &self.version)).unwrap_or_default();
        let path = self
            .directory
            .join(format!("{:x}.json", Sha256::digest(key)));
        if let Some(response) = cached(&path, root, commit, &self.version) {
            return Some(response);
        }
        let build = tokio::time::timeout(self.timeout, (self.source)(root.into(), commit.into()));
        let response = tokio::select! {
            result = build => match result {
                Ok(Ok(graph)) => convert(graph, commit),
                Ok(Err(error)) => ImportResponse::unavailable(format!("opcore could not build an import graph: {error}")),
                Err(_) => ImportResponse::unavailable("opcore timed out"),
            },
            // A closed channel also means the service is gone.
            _ = stop.wait_for(|stopping| *stopping) => return None,
        };
        let record = Record {
            repository: root.into(),
            commit: commit.into(),
            version: self.version.clone(),
            response: response.clone(),
        };
        save(&path, &record);
        Some(response)
    }
}

fn cached(
    path: &std::path::Path,
    root: &str,
    commit: &str,
    version: &str,
) -> Option<ImportResponse> {
    let record: Record = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    if record.repository != root || record.commit != commit || record.version != version {
        return None;
    }
    match &record.response {
        ImportResponse::Ready(graph) if graph.commit == commit => Some(record.response),
        ImportResponse::Unavailable { .. } => Some(record.response),
        _ => None,
    }
}

fn save(path: &std::path::Path, record: &Record) {
    let Some(dir) = path.parent() else { return };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let Ok(mut tmp) = tempfile::NamedTempFile::new_in(dir) else {
        return;
    };
    if serde_json::to_writer(tmp.as_file_mut(), record).is_ok() {
        let _ = tmp.persist(path);
    }
}

/// Partial coverage is still a usable graph; truncated or unsupported graphs are not.
pub(super) fn convert(graph: DependencyGraph, commit: &str) -> ImportResponse {
    if graph.files_truncated
        || graph.edges_truncated
        || graph.coverage.get("edgesTruncated") == Some(&Value::Bool(true))
    {
        return ImportResponse::unavailable("opcore import graph is truncated");
    }
    let unsupported = graph
        .coverage
        .get("unsupportedFiles")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if graph.file_paths.is_empty() && unsupported > 0 {
        return ImportResponse::unavailable("opcore reports this repository unsupported");
    }
    ImportResponse::Ready(ImportGraph {
        commit: commit.into(),
        files: graph.file_paths,
        edges: graph
            .edges
            .into_iter()
            .map(|edge| ImportEdge {
                source: edge.source,
                target: edge.target,
                kind: match edge.kind {
                    DependencyKind::Runtime => ImportKind::Runtime,
                    DependencyKind::TypeOnly => ImportKind::TypeOnly,
                    DependencyKind::Structural => ImportKind::Structural,
                },
            })
            .collect(),
        coverage: graph.coverage,
    })
}
