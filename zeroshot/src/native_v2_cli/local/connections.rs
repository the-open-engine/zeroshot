use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::BufReader;
use crate::execution::platform::{FileAccess, private_file};
use std::path::{Path, PathBuf};

use fs2::FileExt;
#[cfg(test)]
use openengine_cluster_protocol::RuntimePlan;
use openengine_cluster_protocol::{
    ConnectionDeleteRequest, ConnectionDeleteResult, ConnectionKey, ConnectionListRequest,
    ConnectionListResult, ConnectionMutationResult, ConnectionScope, ConnectionSetRequest,
    ConnectionSummary, EnvironmentVariableName, RunConnectionValues, StaticConnectionValues,
    STATIC_CONNECTION_KIND,
};

use super::{NativeV2CliError, local_io, local_message, prepare_private_directory};
use crate::native_v2_cli::support::{
    CommitPaths, cleanup_temporary, remove_abandoned_temporaries, write_and_commit,
};
use crate::native_v2_supervisor::RunEnvironment;

const CONNECTIONS_FILE: &str = "connections.json";
const CONNECTIONS_LOCK_FILE: &str = "connections.lock";

type StoredConnections = BTreeMap<ConnectionKey, StaticConnectionValues>;

pub(super) struct LocalConnectionStore {
    root: PathBuf,
}

/// One operator-configured connection. The caller authorizes its destination before using a secret.
pub(crate) fn read_named(
    root: &std::path::Path,
    key: &ConnectionKey,
) -> Result<StaticConnectionValues, NativeV2CliError> {
    let store = LocalConnectionStore::new(root.to_owned());
    let lock = store.lock()?;
    FileExt::lock_shared(&lock).map_err(local_io)?;
    store
        .read()?
        .remove(key)
        .ok_or_else(|| local_message(format!("unknown resource connection {key}")))
}

/// Read one immutable projection for a direct submission. The queue carries only field names.
pub(crate) fn read_selected(
    root: &Path,
    requirements: BTreeMap<ConnectionKey, BTreeSet<EnvironmentVariableName>>,
) -> Result<RunConnectionValues, NativeV2CliError> {
    LocalConnectionStore::new(root.to_owned())
        .resolve_requirements(requirements, &RunConnectionValues::new())
}

/// A public checkout without a saved credential remains anonymous. Never interpret an unreadable
/// store as absent, and do not create state for a public checkout.
pub(crate) fn optional_github_token(root: &Path) -> Result<Option<String>, NativeV2CliError> {
    if !root.join(CONNECTIONS_FILE).try_exists().map_err(local_io)? {
        return Ok(None);
    }
    let store = LocalConnectionStore::new(root.to_owned());
    let lock = store.lock()?;
    FileExt::lock_shared(&lock).map_err(local_io)?;
    let values = store.read()?;
    Ok(values
        .iter()
        .find(|(key, _)| key.as_str() == "github")
        .and_then(|(_, values)| {
            values
                .as_map()
                .iter()
                .find(|(field, _)| field.as_str() == "GH_TOKEN")
        })
        .map(|(_, token)| token.clone()))
}

/// A registered native process exports only connection and field names. Values stay here.
pub(crate) fn registered_keys()
-> Result<BTreeMap<String, Vec<EnvironmentVariableName>>, NativeV2CliError> {
    let store = LocalConnectionStore::new(super::default_local_state_root()?);
    let lock = store.lock()?;
    FileExt::lock_shared(&lock).map_err(local_io)?;
    Ok(store
        .read()?
        .into_iter()
        .map(|(key, values)| {
            let names = values.as_map().keys().cloned().collect();
            (key.as_str().to_owned(), names)
        })
        .collect())
}

/// A missing binding must never fall back to an anonymous checkout or another account.
pub(crate) fn registered_github_token(
    request: &openengine_cluster_protocol::TargetRunRequest,
) -> Result<Option<String>, NativeV2CliError> {
    let Some(key) = &request.checkout_connection else {
        return Ok(None);
    };
    let source = request
        .submission
        .source
        .as_ref()
        .ok_or_else(|| local_message("checkout connection requires a source"))?;
    if key.as_str() != "github"
        || request.github_token.is_some()
        || request.git_credentials.is_some()
        || request.connection_resolver.is_some()
        || request
            .upstream_proxy
            .as_ref()
            .is_some_and(|proxy| proxy.hosts.iter().any(|host| host == "github.com"))
        || source
            .remote
            .as_ref()
            .is_some_and(|remote| remote.connection.is_some())
        || !crate::source_code_provider::adapters::core::source_remote(source)
            .starts_with("https://github.com/")
    {
        return Err(local_message("incompatible checkout connection"));
    }
    let values = read_named(&super::default_local_state_root()?, key)?;
    values
        .as_map()
        .iter()
        .find(|(name, value)| name.as_str() == "GH_TOKEN" && !value.is_empty())
        .map(|(_, token)| Some(token.clone()))
        .ok_or_else(|| {
            local_message("checkout requires GH_TOKEN on the runner's github connection")
        })
}

pub(crate) fn resolve_registered(
    submission: &openengine_cluster_protocol::RunSubmission,
    explicit: &RunConnectionValues,
) -> Result<RunEnvironment, NativeV2CliError> {
    if submission
        .connection_requirements()
        .keys()
        .all(|key| explicit.contains_key(key))
    {
        return RunEnvironment::exact_for_submission(submission, explicit.clone())
            .map_err(Into::into);
    }
    LocalConnectionStore::new(super::default_local_state_root()?)
        .resolve_submission(submission, explicit)
}

impl LocalConnectionStore {
    pub(super) fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub(super) fn list(
        &self,
        request: ConnectionListRequest,
    ) -> Result<ConnectionListResult, NativeV2CliError> {
        require_user_scope(request.scope)?;
        let lock = self.lock()?;
        FileExt::lock_shared(&lock).map_err(local_io)?;
        let connections = self.read()?;
        Ok(ConnectionListResult {
            connections: connections
                .into_iter()
                .map(|(key, values)| summary(key, values.field_names()))
                .collect(),
        })
    }

    pub(super) fn set(
        &self,
        request: ConnectionSetRequest,
    ) -> Result<ConnectionMutationResult, NativeV2CliError> {
        require_user_scope(request.scope)?;
        let _lock = self.lock_for_update()?;
        let mut connections = self.read()?;
        let result = ConnectionMutationResult {
            connection: summary(request.key.clone(), request.values.field_names()),
        };
        connections.insert(request.key, request.values);
        self.write(&connections)?;
        Ok(result)
    }

    pub(super) fn delete(
        &self,
        request: ConnectionDeleteRequest,
    ) -> Result<ConnectionDeleteResult, NativeV2CliError> {
        require_user_scope(request.scope)?;
        let _lock = self.lock_for_update()?;
        let mut connections = self.read()?;
        let deleted = connections.remove(&request.key).is_some();
        if deleted {
            self.write(&connections)?;
        }
        Ok(ConnectionDeleteResult { deleted })
    }

    #[cfg(test)]
    pub(super) fn resolve(
        &self,
        runtime: &RuntimePlan,
        definition: Option<&openengine_cluster_protocol::RuntimeEnvironment>,
        explicit: &RunConnectionValues,
    ) -> Result<RunEnvironment, NativeV2CliError> {
        let requirements =
            openengine_cluster_protocol::run_connection_requirements(runtime, definition);
        let resolved = self.resolve_requirements(requirements, explicit)?;
        RunEnvironment::exact(runtime, definition, resolved).map_err(Into::into)
    }

    pub(super) fn resolve_submission(
        &self,
        submission: &openengine_cluster_protocol::RunSubmission,
        explicit: &RunConnectionValues,
    ) -> Result<RunEnvironment, NativeV2CliError> {
        let requirements = submission
            .connection_requirements()
            .into_iter()
            .map(|(key, fields)| (key, fields.into_iter().collect()))
            .collect();
        let resolved = self.resolve_requirements(requirements, explicit)?;
        RunEnvironment::exact_for_submission(submission, resolved).map_err(Into::into)
    }

    /// Native authentication may satisfy only wholly absent connections. Existing values must
    /// pass the same shape checks as ordinary resolution before any credential helper starts.
    pub(super) fn missing_submission_connections(
        &self,
        submission: &openengine_cluster_protocol::RunSubmission,
        explicit: &RunConnectionValues,
    ) -> Result<BTreeSet<ConnectionKey>, NativeV2CliError> {
        let requirements = submission.connection_requirements();
        if requirements.is_empty() {
            return Ok(BTreeSet::new());
        }
        let lock = self.lock()?;
        FileExt::lock_shared(&lock).map_err(local_io)?;
        let stored = self.read()?;
        let mut missing = BTreeSet::new();
        for (key, fields) in requirements {
            if explicit.contains_key(&key) || stored.contains_key(&key) {
                resolve_connection(&key, &fields.into_iter().collect(), explicit, &stored)?;
            } else {
                missing.insert(key);
            }
        }
        Ok(missing)
    }

    fn resolve_requirements(
        &self,
        requirements: BTreeMap<ConnectionKey, BTreeSet<EnvironmentVariableName>>,
        explicit: &RunConnectionValues,
    ) -> Result<RunConnectionValues, NativeV2CliError> {
        if requirements.is_empty() {
            return Ok(RunConnectionValues::new());
        }
        let lock = self.lock()?;
        FileExt::lock_shared(&lock).map_err(local_io)?;
        let stored = self.read()?;
        let mut resolved = RunConnectionValues::new();
        for (key, fields) in requirements {
            resolved.insert(
                key.clone(),
                StaticConnectionValues::new(resolve_connection(&key, &fields, explicit, &stored)?)
                    .map_err(|_| local_message("resolved connection shape is invalid"))?,
            );
        }
        Ok(resolved)
    }

    fn lock(&self) -> Result<File, NativeV2CliError> {
        prepare_private_directory(&self.root)?;
        let path = self.root.join(CONNECTIONS_LOCK_FILE);
        let file = private_file(&path, FileAccess::ReadWrite).map_err(local_io)?;
        Ok(file)
    }

    /// Locks the store exclusively, then removes abandoned saves that may hold deleted secrets.
    fn lock_for_update(&self) -> Result<File, NativeV2CliError> {
        let lock = self.lock()?;
        lock.lock_exclusive().map_err(local_io)?;
        remove_abandoned_temporaries(&self.root, "connections")?;
        Ok(lock)
    }

    fn read(&self) -> Result<StoredConnections, NativeV2CliError> {
        let path = self.root.join(CONNECTIONS_FILE);
        let read_error = |error| {
            local_message(format!(
                "local connection store {} could not be read: {error}",
                path.display()
            ))
        };
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            Err(error) => return Err(read_error(error)),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(local_message(format!(
                "local connection store {} is not a regular file",
                path.display()
            )));
        }
        let file = private_file(&path, FileAccess::Read).map_err(read_error)?;
        serde_json::from_reader(BufReader::new(file)).map_err(|error| {
            local_message(format!(
                "local connection store {} is malformed at line {} column {}",
                path.display(),
                error.line(),
                error.column()
            ))
        })
    }

    fn write(&self, connections: &StoredConnections) -> Result<(), NativeV2CliError> {
        let temporary = temporary_path(&self.root);
        let mut encoded = serde_json::to_vec(connections)
            .map_err(|_| local_message("local connection store could not be encoded"))?;
        encoded.push(b'\n');
        let result = (|| {
            let file = private_file(&temporary, FileAccess::CreateNew).map_err(local_io)?;
            let destination = self.root.join(CONNECTIONS_FILE);
            write_and_commit(
                file,
                &encoded,
                CommitPaths {
                    temporary: &temporary,
                    destination: &destination,
                    parent: &self.root,
                },
            )
        })();
        cleanup_temporary(result, &temporary)
    }
}

fn resolve_connection(
    key: &ConnectionKey,
    fields: &BTreeSet<EnvironmentVariableName>,
    explicit: &RunConnectionValues,
    stored: &StoredConnections,
) -> Result<BTreeMap<EnvironmentVariableName, String>, NativeV2CliError> {
    let source = if let Some(values) = explicit.get(key) {
        let source = values.as_map();
        if source.len() != fields.len() || fields.iter().any(|field| !source.contains_key(field)) {
            return Err(local_message(format!(
                "explicit connection {key} does not exactly define its required fields"
            )));
        }
        source
    } else {
        stored
            .get(key)
            .map(StaticConnectionValues::as_map)
            .ok_or_else(|| local_message(format!("required connection {key} is unavailable")))?
    };
    fields
        .iter()
        .map(|field| {
            let value = source.get(field).cloned().ok_or_else(|| {
                local_message(format!(
                    "connection {key} is missing required field {field}"
                ))
            })?;
            Ok((field.clone(), value))
        })
        .collect()
}

fn temporary_path(root: &Path) -> PathBuf {
    root.join(format!("connections.{}.tmp", uuid::Uuid::now_v7()))
}

fn require_user_scope(scope: ConnectionScope) -> Result<(), NativeV2CliError> {
    if scope == ConnectionScope::User {
        Ok(())
    } else {
        Err(local_message(
            "organization-scoped connections require a hosted target",
        ))
    }
}

fn summary(key: ConnectionKey, fields: Vec<EnvironmentVariableName>) -> ConnectionSummary {
    ConnectionSummary {
        key,
        scope: ConnectionScope::User,
        kind: STATIC_CONNECTION_KIND.to_owned(),
        fields,
    }
}

#[cfg(test)]
#[path = "connections/tests.rs"]
mod tests;
