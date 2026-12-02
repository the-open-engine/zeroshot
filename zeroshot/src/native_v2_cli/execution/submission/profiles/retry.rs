//! Freeze only profile preparation; the target remains the authority for submission receipts.
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

use fs2::FileExt;
use openengine_cluster_protocol::{RunProfileName, RunProfileScope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::ResolvedRunProfile;
use crate::execution::platform::{FileAccess, private_directory, private_file};
use crate::native_v2_cli::{
    NativeV2CliBackend, NativeV2CliError, ProfileQualifier, RunCommand, RunSelection,
};
use crate::native_v2_cli::support::{CommitPaths, cleanup_temporary, write_and_commit};

const MAX_BYTES: usize = 4 * 1024 * 1024;
type Selection = (Option<RunProfileName>, Option<RunProfileScope>);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SavedProfile {
    selection: Selection,
    resolved: ResolvedRunProfile,
}

pub(in crate::native_v2_cli::execution::submission) struct ProfileRetry {
    root: PathBuf,
    destination: PathBuf,
    selection: Selection,
    _lock: File,
}

impl ProfileRetry {
    pub(in crate::native_v2_cli::execution::submission) async fn open<B: NativeV2CliBackend>(
        run: &RunCommand,
        backend: &B,
    ) -> Result<Option<Self>, NativeV2CliError> {
        let (Some(target), Some(key), RunSelection::Profile(reference)) =
            (&run.target, &run.submission_key, &run.selection)
        else {
            return Ok(None);
        };
        if run.validate_only
            || reference
                .as_ref()
                .is_some_and(|value| value.qualifier == Some(ProfileQualifier::Local))
        {
            return Ok(None);
        }
        let Some(namespace) = backend.profile_retry_namespace(target).await? else {
            return Ok(None);
        };
        let selection = (
            reference.as_ref().map(|value| value.name.clone()),
            reference.as_ref().and_then(|value| match value.qualifier {
                Some(ProfileQualifier::User) => Some(RunProfileScope::User),
                Some(ProfileQualifier::Org) => Some(RunProfileScope::Org),
                _ => None,
            }),
        );
        let bytes = serde_json::to_vec(&(namespace, key)).map_err(|_| invalid())?;
        let root = crate::native_v2_cli::default_local_state_root()?.join("profile-retries");
        Self::open_at(root, format!("{:x}", Sha256::digest(bytes)), selection)
            .await
            .map(Some)
    }

    async fn open_at(
        root: PathBuf,
        digest: String,
        selection: Selection,
    ) -> Result<Self, NativeV2CliError> {
        private_directory(&root).map_err(io)?;
        let destination = root.join(format!("{digest}.json"));
        let lock_path = root.join(format!("{digest}.lock"));
        let lock = tokio::task::spawn_blocking(move || {
            let file = private_file(&lock_path, FileAccess::ReadWrite).map_err(io)?;
            file.lock_exclusive().map_err(io)?;
            Ok::<_, NativeV2CliError>(file)
        })
        .await
        .map_err(|_| invalid())??;
        Ok(Self {
            root,
            destination,
            selection,
            _lock: lock,
        })
    }

    pub(in crate::native_v2_cli::execution::submission) fn read(
        &self,
    ) -> Result<Option<ResolvedRunProfile>, NativeV2CliError> {
        let file = match private_file(&self.destination, FileAccess::Read) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io(error)),
        };
        let mut bytes = Vec::new();
        file.take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid());
        }
        let saved: SavedProfile =
            openengine_cluster_protocol::bounded_json_from_slice(&bytes).map_err(|_| invalid())?;
        if saved.selection != self.selection {
            return Err(NativeV2CliError::Usage(
                "submission key already belongs to a different profile selection".into(),
            ));
        }
        Ok(Some(saved.resolved))
    }

    pub(in crate::native_v2_cli::execution::submission) fn save(
        &self,
        resolved: &ResolvedRunProfile,
    ) -> Result<(), NativeV2CliError> {
        // Targeted local profiles retain their existing local resolution semantics.
        if resolved.remote_selector.is_none() || self.read()?.is_some() {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&SavedProfile {
            selection: self.selection.clone(),
            resolved: resolved.clone(),
        })
        .map_err(|_| invalid())?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid());
        }
        let temporary = self.root.join(format!("{}.tmp", uuid::Uuid::now_v7()));
        let file = private_file(&temporary, FileAccess::CreateNew).map_err(io)?;
        cleanup_temporary(
            write_and_commit(
                file,
                &bytes,
                CommitPaths {
                    temporary: &temporary,
                    destination: &self.destination,
                    parent: &self.root,
                },
            ),
            &temporary,
        )
    }
}

fn invalid() -> NativeV2CliError {
    NativeV2CliError::Usage(
        "saved profile retry preparation is invalid or exceeds its bound".into(),
    )
}
fn io(error: std::io::Error) -> NativeV2CliError {
    NativeV2CliError::Local(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

    #[tokio::test]
    async fn profile_snapshot_survives_reopen_and_rejects_selection_changes_and_corruption() {
        let root = tempfile::tempdir().assert_value();
        let directory = root.path().join("snapshots");
        let selection = (
            Some(RunProfileName::new("original").assert_value()),
            Some(RunProfileScope::Org),
        );
        let retry = ProfileRetry::open_at(directory.clone(), "key".into(), selection.clone())
            .await
            .assert_value();
        assert!(retry.read().assert_value().is_none());
        let selector = openengine_cluster_protocol::RunProfileSelector {
            name: selection.0.clone().assert_value(),
            scope: RunProfileScope::Org,
        };
        let profile = crate::native_v2_cli::tests::support::FakeBackend::default()
            .profile_show(Some("standalone"), selector.clone())
            .await
            .assert_value();
        let resolved = super::super::from_profile(profile, Some(selector));
        retry.save(&resolved).assert_value();
        let path = retry.destination.clone();
        drop(retry);
        let reopened = ProfileRetry::open_at(directory.clone(), "key".into(), selection)
            .await
            .assert_value();
        let saved = reopened.read().assert_value().assert_value();
        assert_eq!(saved.graph, resolved.graph);
        assert_eq!(saved.runtime, resolved.runtime);
        assert_eq!(saved.remote_selector, resolved.remote_selector);
        drop(reopened);
        let changed = ProfileRetry::open_at(directory, "key".into(), (None, None))
            .await
            .assert_value();
        assert!(
            changed
                .read()
                .assert_error()
                .to_string()
                .contains("different profile selection")
        );
        std::fs::write(&path, b"invalid").assert_value();
        assert!(changed.read().is_err());
        std::fs::write(&path, vec![b' '; MAX_BYTES + 1]).assert_value();
        assert!(changed.read().is_err());
    }
}
