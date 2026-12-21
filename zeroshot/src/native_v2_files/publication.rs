//! Host-side capture before request visibility or primary graph completion.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use async_trait::async_trait;
use openengine_cluster_protocol::{FieldName, PublishedFile, PublishedFiles, UnixTimestampMillis};
use openengine_cluster_server::identity::ConnectionIdentity;
use super::{DiskFileStore, FileAccess, FilePublicationOwner, Result};

/// Validate the complete receipt against the caller's durable and public record envelopes.
pub type PublicationPreflight = Arc<dyn Fn(&PublishedFiles) -> Result<()> + Send + Sync>;

#[derive(Clone)]
pub struct FilePublication {
    pub owner: FilePublicationOwner,
    /// Original admission identity; storage ownership remains private and unchanged.
    pub public_run_id: Option<openengine_cluster_protocol::RunId>,
    pub paths: BTreeMap<FieldName, String>,
    /// The runner's current host-accepted input roots; a path may name a file under one.
    pub inputs: Vec<PathBuf>,
    pub now: UnixTimestampMillis,
    pub cancellation: crate::execution::driver::DriverCancellation,
    pub preflight: PublicationPreflight,
}

#[async_trait]
pub trait RunFilePublisher: Send + Sync {
    /// Call the supplied preflight before committing a publication, including on receipt replay.
    async fn publish(&self, request: FilePublication) -> Result<PublishedFiles>;
}

/// Host-owned managed storage. Both operations run on the engine's blocking I/O pool.
pub trait ManagedPublicationStore: Send + Sync {
    /// Authorize the identity and confine every path to the workspace or one of the request's
    /// input roots, as [`super::filepath_source`] does. Preflight the full
    /// receipt, honor cancellation, and commit the bytes and receipt atomically before returning.
    /// Repeating the same owner and paths must recover the same committed bytes and receipt.
    fn capture(
        &self,
        identity: &ConnectionIdentity,
        workspace: &Path,
        request: &FilePublication,
    ) -> Result<PublishedFiles>;

    /// Look up the authorized owner's committed receipt without opening the workspace.
    /// Return None only for a missing commit. Conflicts and storage failures must return errors.
    fn committed_receipt(
        &self,
        identity: &ConnectionIdentity,
        request: &FilePublication,
    ) -> Result<Option<PublishedFiles>>;
}

impl ManagedPublicationStore for DiskFileStore {
    fn capture(
        &self,
        identity: &ConnectionIdentity,
        workspace: &Path,
        request: &FilePublication,
    ) -> Result<PublishedFiles> {
        self.capture_publication(
            &FileAccess {
                target: self.target(),
                identity,
            },
            workspace,
            request,
        )
    }

    fn committed_receipt(
        &self,
        identity: &ConnectionIdentity,
        request: &FilePublication,
    ) -> Result<Option<PublishedFiles>> {
        self.publication_receipt(
            &FileAccess {
                target: self.target(),
                identity,
            },
            request,
        )
    }
}

/// Managed storage, and the identity it is written as, for files under input roots.
pub type InputPublicationStore = (Arc<dyn ManagedPublicationStore>, ConnectionIdentity);

/// The local placement records references into the user's original working root.
/// Accepted inputs are private copies released with the run, so their files are captured.
pub struct LocalFilePublisher {
    pub workspace: PathBuf,
    /// Managed storage that captures absolute paths outside the workspace, confined to the input
    /// roots; without it they are refused.
    pub inputs: Option<InputPublicationStore>,
}

#[async_trait]
impl RunFilePublisher for LocalFilePublisher {
    async fn publish(&self, request: FilePublication) -> Result<PublishedFiles> {
        let root = self.workspace.clone();
        let inputs = self.inputs.clone();
        tokio::task::spawn_blocking(move || {
            if request.cancellation.is_cancelled() {
                return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
            }
            let mut files = PublishedFiles::new();
            let mut captured = BTreeMap::new();
            // The store confines these to the input roots and replays a committed receipt after
            // they are released. A redirected working root delegates nothing.
            let delegate = inputs.is_some() && root.canonicalize().is_ok_and(|real| real == root);
            for (field, path) in &request.paths {
                match local_reference(&root, path) {
                    Ok(file) => {
                        files.insert(field.clone(), file);
                    }
                    Err(_) if delegate && Path::new(path).is_absolute() => {
                        captured.insert(field.clone(), path.clone());
                    }
                    Err(error) => return Err(artifact_error(field, path, error)),
                }
            }
            let Some((store, identity)) = inputs.filter(|_| !captured.is_empty()) else {
                (request.preflight)(&files)?;
                return Ok(files);
            };
            let references = files.clone();
            let preflight = request.preflight.clone();
            let managed = store.capture(
                &identity,
                &root,
                &FilePublication {
                    paths: captured,
                    // The store preflights the complete receipt before it imports any bytes.
                    preflight: Arc::new(move |managed| {
                        let mut complete = references.clone();
                        complete.extend(managed.clone());
                        preflight(&complete)
                    }),
                    ..request
                },
            )?;
            files.extend(managed);
            Ok(files)
        })
        .await
        .map_err(|_| super::invalid("filepath validation task failed"))?
    }
}

fn local_reference(root: &Path, path: &str) -> Result<PublishedFile> {
    let resolved = super::workspace::local_workspace_path(root, path)?;
    let requested = root.join(path);
    let path = requested.strip_prefix(root).unwrap_or_else(|_| {
        resolved
            .strip_prefix(root)
            .expect("validated workspace path")
    });
    let path = path
        .to_str()
        .ok_or_else(|| super::invalid("filepath is not UTF-8"))?;
    Ok(PublishedFile::Local {
        root: root
            .to_str()
            .ok_or_else(|| super::invalid("working root is not UTF-8"))?
            .to_owned(),
        path: if path.is_empty() { "." } else { path }.to_owned(),
    })
}

/// Name the artifact field in a refused path.
pub(super) fn artifact_error(
    field: &FieldName,
    path: &str,
    error: std::io::Error,
) -> std::io::Error {
    std::io::Error::new(
        error.kind(),
        format!("artifacts.{} path {path:?}: {error}", field.as_str()),
    )
}

pub struct ManagedFilePublisher {
    pub workspace: PathBuf,
    pub store: Arc<dyn ManagedPublicationStore>,
    pub identity: ConnectionIdentity,
}

#[async_trait]
impl RunFilePublisher for ManagedFilePublisher {
    async fn publish(&self, request: FilePublication) -> Result<PublishedFiles> {
        let workspace = self.workspace.clone();
        let store = self.store.clone();
        let identity = self.identity.clone();
        // A detached waiter never cancels a started atomic catalog mutation.
        tokio::task::spawn_blocking(move || store.capture(&identity, &workspace, &request))
            .await
            .map_err(|_| super::invalid("artifact capture task failed"))?
    }
}

/// Recheck confinement each time a local reference is opened; these bytes are never retained.
pub fn open_local_publication(
    reference: &PublishedFile,
    output: &mut dyn std::io::Write,
) -> Result<()> {
    let PublishedFile::Local { root, path } = reference else {
        return Err(super::invalid("live local reference required"));
    };
    let root = std::path::Path::new(root);
    let path = super::workspace::local_workspace_path(root, path)?;
    super::pack(&path, output)
}

/// Project a complete retained legacy receipt without interpreting authored JSON selections.
/// Its frozen source owner stays private in the file catalog and is reauthorized on redemption.
pub fn canonical_address(
    root: &openengine_cluster_protocol::RunId,
    address: &openengine_cluster_protocol::FileAddress,
) -> openengine_cluster_protocol::FileAddress {
    use openengine_cluster_protocol::{FileAddress, FilePath, FileScope};
    use sha2::{Digest, Sha256};
    if !matches!(address.scope, FileScope::Run { .. })
        || address.path.as_str().starts_with("publications/")
    {
        return address.clone();
    }
    let digest =
        Sha256::digest(serde_json::to_vec(address).expect("typed file address serializes"));
    // Workspace seeds use the last path component as their destination.
    let name = address
        .path
        .as_str()
        .rsplit('/')
        .find(|name| !name.is_empty())
        .unwrap_or("workspace");
    FileAddress {
        scope: FileScope::Run {
            run_id: root.clone(),
        },
        path: FilePath::new(format!("publications/legacy-{digest:x}/{name}"))
            .expect("bounded publication address"),
    }
}

pub(crate) fn public_files(root: &openengine_cluster_protocol::RunId, files: &mut PublishedFiles) {
    for file in files.values_mut() {
        if let PublishedFile::Managed { address, .. } = file {
            *address = canonical_address(root, address);
        }
    }
}

/// A full old receipt is redeemed by exact address; only canonical references and enumeration
/// ask the host to bind a run. This prevents a legacy file link becoming a run alias.
pub fn request_run(
    request: &openengine_cluster_protocol::FileRequest,
) -> Option<&openengine_cluster_protocol::RunId> {
    use openengine_cluster_protocol::{FileRequest, FileScope};
    let scope = match request {
        FileRequest::List { scope, .. } => scope,
        FileRequest::ListMembers { selection } | FileRequest::Download { selection }
            if selection.address.path.as_str().starts_with("publications/") =>
        {
            &selection.address.scope
        }
        _ => return None,
    };
    match scope {
        FileScope::Run { run_id } => Some(run_id),
        _ => None,
    }
}
