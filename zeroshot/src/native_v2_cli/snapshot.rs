//! Private, locked and atomically committed input resolution snapshots.
use super::{
    NativeV2CliError,
    support::{invalid, io},
};
use std::{fs::File, io::Read, path::PathBuf};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use crate::execution::platform::{FileAccess, private_directory, private_file};
use openengine_cluster_protocol::{PreparedResource, ResourceRequest, StaticConnectionValues};

pub(super) const MAX_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;

/// The caller must select the current connection and validate its access before every lookup.
pub(crate) async fn resolve_named(
    root: &std::path::Path,
    principal: (&str, &str),
    request: &ResourceRequest,
    access: (
        &StaticConnectionValues,
        &std::collections::BTreeMap<String, String>,
    ),
) -> Result<PreparedResource, NativeV2CliError> {
    let cache = if let Some(key) = &request.submission_key {
        let binding = serde_json::to_vec(&(principal, &request.connection, access.0))
            .map_err(|_| invalid("invalid resource authority"))?;
        let namespace = format!("{:x}", Sha256::digest(binding));
        Some(
            SnapshotCache::open(
                root.join("resource-inputs"),
                &namespace,
                key,
                request.clone(),
            )
            .await?,
        )
    } else {
        None
    };
    if let Some(result) = cache.as_ref().map(|c| c.read()).transpose()?.flatten() {
        return Ok(result);
    }
    let network = crate::native_v2_review::resource::ResourceNetwork::from_snapshot(access.1);
    let result = crate::native_v2_review::resource::resolve_connection(request, access.0, &network)
        .await
        .map_err(|e| invalid(&e))?;
    if let Some(cache) = cache {
        cache.write(&result)?;
    }
    Ok(result)
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SavedReview<I, T> {
    identity: I,
    prepared: T,
}

pub(crate) struct SnapshotCache<I> {
    pub(crate) root: PathBuf,
    pub(crate) destination: PathBuf,
    identity: I,
    _guard: File,
}
impl<I: serde::de::DeserializeOwned + Serialize + PartialEq> SnapshotCache<I> {
    pub(crate) async fn open(
        root: PathBuf,
        namespace: &str,
        key: &openengine_cluster_protocol::IdempotencyKey,
        identity: I,
    ) -> Result<Self, NativeV2CliError> {
        Self::open_at(root, cache_key(namespace, key)?, identity).await
    }
    pub(crate) async fn open_at(
        root: PathBuf,
        digest: String,
        identity: I,
    ) -> Result<Self, NativeV2CliError> {
        private_directory(&root).map_err(io)?;
        let destination = root.join(format!("{digest}.json"));
        let lock_path = root.join(format!("{digest}.lock"));
        let guard = tokio::task::spawn_blocking(move || lock_file(&lock_path))
            .await
            .map_err(|_| invalid("review retry lock is unavailable"))??;
        Ok(Self {
            root,
            destination,
            identity,
            _guard: guard,
        })
    }
    pub(crate) fn read<T: serde::de::DeserializeOwned>(
        &self,
    ) -> Result<Option<T>, NativeV2CliError> {
        let Some(saved): Option<SavedReview<I, T>> = read_private(
            &self.destination,
            "saved review input is invalid or exceeds its bound",
        )?
        else {
            return Ok(None);
        };
        if saved.identity != self.identity {
            return Err(invalid(
                "submission key already belongs to different review input or authored configuration",
            ));
        }
        Ok(Some(saved.prepared))
    }
    pub(crate) fn write<T: Serialize>(&self, prepared: &T) -> Result<(), NativeV2CliError> {
        let bytes = serde_json::to_vec(&SavedReview {
            identity: &self.identity,
            prepared,
        })
        .map_err(|_| invalid("resolved review input is invalid"))?;
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(invalid("resolved review input exceeds its bound"));
        }
        let temporary = self.root.join(format!("{}.tmp", uuid::Uuid::now_v7()));
        let file = private_file(&temporary, FileAccess::CreateNew).map_err(io)?;
        let result = crate::native_v2_cli::support::write_and_commit(
            file,
            &bytes,
            crate::native_v2_cli::support::CommitPaths {
                temporary: &temporary,
                destination: &self.destination,
                parent: &self.root,
            },
        );
        crate::native_v2_cli::support::cleanup_temporary(result, &temporary)
    }
}

/// Decode a private retry snapshot under the same byte and JSON nesting limits as profile snapshots.
pub(super) fn read_private<T: serde::de::DeserializeOwned>(
    path: &std::path::Path,
    invalid_message: &str,
) -> Result<Option<T>, NativeV2CliError> {
    let file = match private_file(path, FileAccess::Read) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io(error)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_SNAPSHOT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > MAX_SNAPSHOT_BYTES {
        return Err(invalid(invalid_message));
    }
    openengine_cluster_protocol::bounded_json_from_slice(&bytes)
        .map(Some)
        .map_err(|_| invalid(invalid_message))
}

pub(crate) fn cache_key(
    namespace: &str,
    key: &openengine_cluster_protocol::IdempotencyKey,
) -> Result<String, NativeV2CliError> {
    let bytes = serde_json::to_vec(&(namespace, key))
        .map_err(|_| invalid("review retry identity is invalid"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn lock_file(path: &std::path::Path) -> Result<File, NativeV2CliError> {
    let file = private_file(path, FileAccess::ReadWrite).map_err(io)?;
    file.lock_exclusive().map_err(io)?;
    Ok(file)
}
