use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use fs2::FileExt;
use async_trait::async_trait;
use openengine_cluster_protocol::{RunConnectionRequirements, RunId, is_canonical_uuid_v7};
use serde::{Deserialize, Serialize};

use super::contract::{normalize_origin, prepare_target, validate_target_name};
use super::TargetAdd;
use super::{TargetAccess, TargetConnectorError, TargetRecord, TargetControlAuthority};

const REGISTRY_VERSION: u32 = 5;
const LEGACY_REGISTRY_VERSION: u32 = 4;
const MAX_REGISTRY_BYTES: u64 = 1024 * 1024;
const RECOVERY_AUTHORIZATION_VERSION: u32 = 1;
const MAX_RECOVERY_AUTHORIZATION_BYTES: u64 = 1024 * 1024;

/// Secret-free recovery authority. Source fields are immutable; runtime changes use the
/// pre-admission value as a compare-and-swap guard.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RecoveryConnectionAuthorization {
    pub direct_credentials: Option<crate::native_v2_cli::DirectCredentials>,
    pub connections: RunConnectionRequirements,
    pub source_connections: RunConnectionRequirements,
}

#[async_trait]
pub trait TargetRegistry: Send + Sync {
    fn local_queue_enabled(&self) -> bool {
        false
    }
    fn capability_cache(&self, _target: &TargetRecord) -> Option<PathBuf> {
        None
    }
    fn insert(&self, target: TargetRecord) -> Result<(), TargetConnectorError>;
    fn get(&self, name: &str) -> Result<TargetRecord, TargetConnectorError>;
    fn list(&self) -> Result<Vec<TargetRecord>, TargetConnectorError>;
    async fn login(
        &self,
        target: &TargetRecord,
        authority: &dyn TargetControlAuthority,
    ) -> Result<(), TargetConnectorError>;
    async fn remove(
        &self,
        name: &str,
        authority: &dyn TargetControlAuthority,
    ) -> Result<(), TargetConnectorError>;
    fn record_recovery_authorization(
        &self,
        target_id: &str,
        run_id: &RunId,
        requirements: &RunConnectionRequirements,
    ) -> Result<(), TargetConnectorError>;
    fn recovery_authorization(
        &self,
        target_id: &str,
        run_id: &RunId,
    ) -> Result<RunConnectionRequirements, TargetConnectorError>;
    fn record_recovery_authorization_with_source(
        &self,
        target_id: &str,
        run_id: &RunId,
        authorization: &RecoveryConnectionAuthorization,
    ) -> Result<(), TargetConnectorError> {
        if !authorization.source_connections.is_empty() {
            return Err(TargetConnectorError::RecoveryAuthorizationUnavailable);
        }
        self.record_recovery_authorization(target_id, run_id, &authorization.connections)
    }

    fn recovery_authorization_with_source(
        &self,
        target_id: &str,
        run_id: &RunId,
    ) -> Result<RecoveryConnectionAuthorization, TargetConnectorError> {
        Ok(RecoveryConnectionAuthorization {
            direct_credentials: None,
            connections: self.recovery_authorization(target_id, run_id)?,
            source_connections: RunConnectionRequirements::new(),
        })
    }

    fn replace_recovery_connections(
        &self,
        _target_id: &str,
        _run_id: &RunId,
        _change: (&RunConnectionRequirements, &RunConnectionRequirements),
    ) -> Result<(), TargetConnectorError> {
        Err(TargetConnectorError::RecoveryAuthorizationUnavailable)
    }

    fn stage_recovery_connections(
        &self,
        _target_id: &str,
        _run_id: &RunId,
        _change: (&RunConnectionRequirements, &RunConnectionRequirements),
    ) -> Result<(), TargetConnectorError> {
        Err(TargetConnectorError::RecoveryAuthorizationUnavailable)
    }

    fn reconcile_recovery_connections(
        &self,
        target_id: &str,
        run_id: &RunId,
        observed: &RunConnectionRequirements,
    ) -> Result<RunConnectionRequirements, TargetConnectorError> {
        let trusted = self.recovery_authorization(target_id, run_id)?;
        if trusted != *observed {
            return Err(TargetConnectorError::RecoveryAuthorizationMismatch);
        }
        Ok(trusted)
    }

    fn remove_recovery_authorization(
        &self,
        target_id: &str,
        run_id: &RunId,
    ) -> Result<(), TargetConnectorError>;
}

#[derive(Clone, Debug)]
pub struct FileTargetRegistry {
    path: PathBuf,
}

impl FileTargetRegistry {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Hold the same registry lock as removal across the queue append.
    pub(super) fn lock_registration(
        &self,
        target: &TargetRecord,
    ) -> Result<File, TargetConnectorError> {
        let (lock, state, _) = self.locked_state()?;
        if state.targets.get(&target.name) != Some(target) {
            return Err(TargetConnectorError::RegistrationChanged);
        }
        Ok(lock)
    }

    fn with_state<T>(
        &self,
        mutate: bool,
        operation: impl FnOnce(&mut RegistryState) -> Result<T, TargetConnectorError>,
    ) -> Result<T, TargetConnectorError> {
        let (_lock, mut state, initialized) = self.locked_state()?;
        let result = operation(&mut state)?;
        if mutate || initialized {
            state.version = REGISTRY_VERSION;
            write_registry(&self.path, &state)?;
        }
        Ok(result)
    }

    fn locked_state(&self) -> Result<(File, RegistryState, bool), TargetConnectorError> {
        let parent = self
            .path
            .parent()
            .ok_or(TargetConnectorError::RegistryPath("path has no parent"))?;
        create_private_directory(parent)?;
        let lock_path = self.path.with_extension("lock");
        let lock = open_lock(&lock_path)?;
        lock_registry(&lock, &lock_path, true)?;
        remove_abandoned_temporaries(&self.path)?;
        let (state, initialized) = initialize_registry(&self.path)?;
        Ok((lock, state, initialized))
    }

    async fn locked_state_async(
        &self,
    ) -> Result<(File, RegistryState, bool), TargetConnectorError> {
        let registry = self.clone();
        tokio::task::spawn_blocking(move || registry.locked_state())
            .await
            .map_err(|_| {
                TargetConnectorError::RegistryIo(std::io::Error::other(
                    "target registry lock task failed",
                ))
            })?
    }
}

#[async_trait]
impl TargetRegistry for FileTargetRegistry {
    fn capability_cache(&self, target: &TargetRecord) -> Option<PathBuf> {
        Some(
            self.path
                .with_extension("recovery")
                .join(&target.id)
                .join("capabilities.json"),
        )
    }
    fn local_queue_enabled(&self) -> bool {
        true
    }
    fn list(&self) -> Result<Vec<TargetRecord>, TargetConnectorError> {
        self.with_state(false, |state| Ok(state.targets.values().cloned().collect()))
    }

    async fn login(
        &self,
        target: &TargetRecord,
        authority: &dyn TargetControlAuthority,
    ) -> Result<(), TargetConnectorError> {
        let (_lock, mut state, initialized) = self.locked_state_async().await?;
        if state.targets.get(&target.name) != Some(target) {
            return Err(TargetConnectorError::RegistrationChanged);
        }
        if initialized {
            state.version = REGISTRY_VERSION;
            write_registry(&self.path, &state)?;
        }
        // Match removal's registry -> credential-lock order, including discovery and persistence.
        authority.login(target).await?;
        Ok(())
    }

    async fn remove(
        &self,
        name: &str,
        authority: &dyn TargetControlAuthority,
    ) -> Result<(), TargetConnectorError> {
        if name == "platform" {
            return Err(TargetConnectorError::BuiltinTarget);
        }
        let (_lock, mut state, _) = self.locked_state_async().await?;
        // Refuse before any cleanup, so a refused save cannot leave a registered target without
        // its saved login and recovery data.
        refuse_symlinked_store(&self.path)?;
        let target = state
            .targets
            .get(name)
            .ok_or_else(|| TargetConnectorError::NotFound(name.to_owned()))?;
        super::queue::check_removal(&self.path, target)?;
        // Keep the record until cleanup succeeds, so failures can be retried by name.
        authority.forget(target).await?;
        let _recovery_lock = self.lock_recovery_authorizations()?;
        let directory = self.path.with_extension("recovery").join(&target.id);
        match std::fs::remove_dir_all(directory) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(TargetConnectorError::RegistryIo(error));
            }
            _ => {}
        }
        state.targets.remove(name);
        state.version = REGISTRY_VERSION;
        write_registry(&self.path, &state)
    }

    fn insert(&self, target: TargetRecord) -> Result<(), TargetConnectorError> {
        self.with_state(true, |state| {
            if state.targets.contains_key(&target.name) {
                return Err(TargetConnectorError::AlreadyExists(target.name));
            }
            state.targets.insert(target.name.clone(), target);
            Ok(())
        })
    }

    fn get(&self, name: &str) -> Result<TargetRecord, TargetConnectorError> {
        self.with_state(false, |state| {
            state
                .targets
                .get(name)
                .cloned()
                .ok_or_else(|| TargetConnectorError::NotFound(name.to_owned()))
        })
    }

    fn record_recovery_authorization(
        &self,
        target_id: &str,
        run_id: &RunId,
        requirements: &RunConnectionRequirements,
    ) -> Result<(), TargetConnectorError> {
        self.record_recovery_authorization_with_source(
            target_id,
            run_id,
            &RecoveryConnectionAuthorization {
                direct_credentials: None,
                connections: requirements.clone(),
                source_connections: RunConnectionRequirements::new(),
            },
        )
    }

    fn record_recovery_authorization_with_source(
        &self,
        target_id: &str,
        run_id: &RunId,
        authorized: &RecoveryConnectionAuthorization,
    ) -> Result<(), TargetConnectorError> {
        if !valid_authorization(authorized) {
            return Err(TargetConnectorError::RecoveryAuthorizationInvalid);
        }
        let path = recovery_authorization_path(&self.path, target_id, run_id)?;
        self.with_state(false, |state| {
            if !state.targets.values().any(|target| target.id == target_id) {
                return Err(TargetConnectorError::RegistrationChanged);
            }
            let _lock = self.lock_recovery_authorizations()?;
            if let Some(stored) = read_recovery_authorization(&path)? {
                return if stored.matches(target_id, run_id, authorized) {
                    Ok(())
                } else {
                    Err(TargetConnectorError::RecoveryAuthorizationMismatch)
                };
            }
            let authorization = RecoveryAuthorization {
                version: RECOVERY_AUTHORIZATION_VERSION,
                direct_credentials: authorized.direct_credentials.clone(),
                target_id: target_id.to_owned(),
                run_id: run_id.clone(),
                connection_requirements: authorized.connections.clone(),
                source_connections: authorized.source_connections.clone(),
                pending_connections: Vec::new(),
            };
            write_recovery_authorization(&path, &authorization)
        })
    }

    fn recovery_authorization(
        &self,
        target_id: &str,
        run_id: &RunId,
    ) -> Result<RunConnectionRequirements, TargetConnectorError> {
        self.recovery_authorization_with_source(target_id, run_id)
            .map(|authority| authority.connections)
    }

    fn recovery_authorization_with_source(
        &self,
        target_id: &str,
        run_id: &RunId,
    ) -> Result<RecoveryConnectionAuthorization, TargetConnectorError> {
        let path = recovery_authorization_path(&self.path, target_id, run_id)?;
        let _lock = self.lock_recovery_authorizations()?;
        let authorization = read_recovery_authorization(&path)?
            .ok_or(TargetConnectorError::RecoveryAuthorizationUnavailable)?;
        if !authorization.matches_identity(target_id, run_id) {
            return Err(TargetConnectorError::RecoveryAuthorizationInvalid);
        }
        Ok(RecoveryConnectionAuthorization {
            direct_credentials: authorization.direct_credentials,
            connections: authorization.connection_requirements,
            source_connections: authorization.source_connections,
        })
    }

    fn replace_recovery_connections(
        &self,
        target_id: &str,
        run_id: &RunId,
        (previous, replacement): (&RunConnectionRequirements, &RunConnectionRequirements),
    ) -> Result<(), TargetConnectorError> {
        self.update_recovery_authorization(target_id, run_id, |stored| {
            if stored.connection_requirements != *previous
                && stored.connection_requirements != *replacement
            {
                return Err(TargetConnectorError::RecoveryAuthorizationMismatch);
            }
            stored.connection_requirements = replacement.clone();
            stored
                .pending_connections
                .retain(|value| value != replacement);
            Ok(())
        })
    }

    fn stage_recovery_connections(
        &self,
        target_id: &str,
        run_id: &RunId,
        (previous, replacement): (&RunConnectionRequirements, &RunConnectionRequirements),
    ) -> Result<(), TargetConnectorError> {
        self.update_recovery_authorization(target_id, run_id, |stored| {
            if stored.connection_requirements != *previous {
                return Err(TargetConnectorError::RecoveryAuthorizationMismatch);
            }
            if previous != replacement && !stored.pending_connections.contains(replacement) {
                stored.pending_connections.push(replacement.clone());
            }
            Ok(())
        })
    }

    fn reconcile_recovery_connections(
        &self,
        target_id: &str,
        run_id: &RunId,
        observed: &RunConnectionRequirements,
    ) -> Result<RunConnectionRequirements, TargetConnectorError> {
        self.update_recovery_authorization(target_id, run_id, |stored| {
            if stored.connection_requirements != *observed {
                if !stored.pending_connections.contains(observed) {
                    return Err(TargetConnectorError::RecoveryAuthorizationMismatch);
                }
                stored.connection_requirements = observed.clone();
                stored.pending_connections.retain(|value| value != observed);
            }
            Ok(stored.connection_requirements.clone())
        })
    }

    fn remove_recovery_authorization(
        &self,
        target_id: &str,
        run_id: &RunId,
    ) -> Result<(), TargetConnectorError> {
        let path = recovery_authorization_path(&self.path, target_id, run_id)?;
        let _lock = self.lock_recovery_authorizations()?;
        if let Err(error) = std::fs::remove_file(&path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(registry_io(&path, error));
            }
        }
        Ok(())
    }
}

impl FileTargetRegistry {
    fn update_recovery_authorization<T>(
        &self,
        target_id: &str,
        run_id: &RunId,
        operation: impl FnOnce(&mut RecoveryAuthorization) -> Result<T, TargetConnectorError>,
    ) -> Result<T, TargetConnectorError> {
        let path = recovery_authorization_path(&self.path, target_id, run_id)?;
        self.with_state(false, |state| {
            if !state.targets.values().any(|target| target.id == target_id) {
                return Err(TargetConnectorError::RegistrationChanged);
            }
            let _lock = self.lock_recovery_authorizations()?;
            let mut stored = read_recovery_authorization(&path)?
                .ok_or(TargetConnectorError::RecoveryAuthorizationUnavailable)?;
            if !stored.matches_identity(target_id, run_id) {
                return Err(TargetConnectorError::RecoveryAuthorizationInvalid);
            }
            let result = operation(&mut stored)?;
            if !stored.matches_identity(target_id, run_id) {
                return Err(TargetConnectorError::RecoveryAuthorizationInvalid);
            }
            write_recovery_authorization(&path, &stored)?;
            Ok(result)
        })
    }

    fn lock_recovery_authorizations(&self) -> Result<File, TargetConnectorError> {
        let parent = self
            .path
            .parent()
            .ok_or(TargetConnectorError::RegistryPath("path has no parent"))?;
        create_private_directory(parent)?;
        let lock_path = self.path.with_extension("recovery.lock");
        let lock = open_lock(&lock_path)?;
        lock_registry(&lock, &lock_path, true)?;
        Ok(lock)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RecoveryAuthorization {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direct_credentials: Option<crate::native_v2_cli::DirectCredentials>,
    target_id: String,
    run_id: RunId,
    connection_requirements: RunConnectionRequirements,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    source_connections: RunConnectionRequirements,
    // Persist only already-authorized field names, before dispatch. A lost reply or client crash
    // cannot prove refusal. Keep other unresolved transitions when reconciling concurrent calls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending_connections: Vec<RunConnectionRequirements>,
}

impl RecoveryAuthorization {
    fn matches_identity(&self, target_id: &str, run_id: &RunId) -> bool {
        self.version == RECOVERY_AUTHORIZATION_VERSION
            && self.target_id == target_id
            && self
                .direct_credentials
                .as_ref()
                .is_none_or(|grant| grant.registration_id() == target_id)
            && self.run_id == *run_id
            && valid_authorization(&RecoveryConnectionAuthorization {
                direct_credentials: None,
                connections: self.connection_requirements.clone(),
                source_connections: self.source_connections.clone(),
            })
            && self.pending_connections.iter().all(|connections| {
                valid_authorization(&RecoveryConnectionAuthorization {
                    direct_credentials: None,
                    connections: connections.clone(),
                    source_connections: self.source_connections.clone(),
                })
            })
    }

    fn matches(
        &self,
        target_id: &str,
        run_id: &RunId,
        authorization: &RecoveryConnectionAuthorization,
    ) -> bool {
        self.matches_identity(target_id, run_id)
            && self.direct_credentials == authorization.direct_credentials
            && self.connection_requirements == authorization.connections
            && self.source_connections == authorization.source_connections
    }
}

fn recovery_authorization_path(
    registry_path: &Path,
    target_id: &str,
    run_id: &RunId,
) -> Result<PathBuf, TargetConnectorError> {
    if !valid_uuid(target_id) || !is_canonical_uuid_v7(run_id) {
        return Err(TargetConnectorError::RecoveryAuthorizationInvalid);
    }
    Ok(registry_path
        .with_extension("recovery")
        .join(target_id)
        .join(format!("{}.json", run_id.as_str())))
}

fn canonical_requirements(requirements: &RunConnectionRequirements) -> bool {
    requirements.values().all(|fields| {
        !fields.is_empty()
            && fields
                .windows(2)
                .all(|pair| pair[0].as_str() < pair[1].as_str())
    })
}

fn valid_authorization(authorization: &RecoveryConnectionAuthorization) -> bool {
    canonical_requirements(&authorization.connections)
        && authorization.source_connections.len() <= 1
        && canonical_requirements(&authorization.source_connections)
        && authorization
            .source_connections
            .iter()
            .all(|(key, fields)| {
                valid_source_fields(fields)
                    && authorization
                        .connections
                        .get(key)
                        .is_some_and(|all| fields.iter().all(|field| all.contains(field)))
            })
}

fn valid_source_fields(fields: &[openengine_cluster_protocol::EnvironmentVariableName]) -> bool {
    let names: Vec<_> = fields.iter().map(|field| field.as_str()).collect();
    names == ["GIT_PASSWORD", "GIT_USERNAME"]
        || names == ["GIT_SSH_KNOWN_HOSTS", "GIT_SSH_PRIVATE_KEY"]
}

fn read_recovery_authorization(
    path: &Path,
) -> Result<Option<RecoveryAuthorization>, TargetConnectorError> {
    let Some(mut file) = open_registry(path)? else {
        return Ok(None);
    };
    let metadata = file.metadata().map_err(|error| registry_io(path, error))?;
    if metadata.len() > MAX_RECOVERY_AUTHORIZATION_BYTES {
        return Err(TargetConnectorError::RecoveryAuthorizationInvalid);
    }
    let capacity = usize::try_from(metadata.len())
        .map_err(|_| TargetConnectorError::RecoveryAuthorizationInvalid)?;
    let mut bytes = Vec::with_capacity(capacity);
    file.read_to_end(&mut bytes)
        .map_err(|error| registry_io(path, error))?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| TargetConnectorError::RecoveryAuthorizationInvalid)
}

fn write_recovery_authorization(
    path: &Path,
    authorization: &RecoveryAuthorization,
) -> Result<(), TargetConnectorError> {
    let parent = path
        .parent()
        .ok_or(TargetConnectorError::RecoveryAuthorizationInvalid)?;
    create_private_directory(parent)?;
    let bytes = serde_json::to_vec(authorization)
        .map_err(|_| TargetConnectorError::RecoveryAuthorizationInvalid)?;
    if bytes.len() as u64 > MAX_RECOVERY_AUTHORIZATION_BYTES {
        return Err(TargetConnectorError::RecoveryAuthorizationInvalid);
    }
    write_private_file(path, &bytes)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RegistryState {
    version: u32,
    targets: BTreeMap<String, TargetRecord>,
}

impl Default for RegistryState {
    fn default() -> Self {
        Self {
            version: REGISTRY_VERSION,
            targets: BTreeMap::new(),
        }
    }
}

pub fn default_target_registry_path() -> Result<PathBuf, TargetConnectorError> {
    if let Some(path) = nonempty_env("ZEROSHOT_CONFIG_DIR") {
        return Ok(PathBuf::from(path).join("targets.json"));
    }
    platform_config_root().map(|root| root.join("zeroshot").join("targets.json"))
}

pub(super) fn open_lock(path: &Path) -> Result<File, TargetConnectorError> {
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true);
    set_private_file_mode(&mut options);
    options.open(path).map_err(|error| registry_io(path, error))
}

pub(super) fn lock_registry(
    lock: &File,
    path: &Path,
    exclusive: bool,
) -> Result<(), TargetConnectorError> {
    if exclusive {
        lock.lock_exclusive()
            .map_err(|error| registry_io(path, error))
    } else {
        FileExt::lock_shared(lock).map_err(|error| registry_io(path, error))
    }
}

#[cfg(unix)]
pub(crate) fn seed_registered_cli(path: &Path, origin: &str) -> Result<(), TargetConnectorError> {
    let platform = prepare_target(TargetAdd {
        allow_offline: false,
        name: "platform".to_owned(),
        url: origin.to_owned(),
        direct: false,
    })?;
    let mut registry = RegistryState::default();
    registry.targets.insert(platform.name.clone(), platform);
    write_registry(path, &registry)
}

fn initialize_registry(path: &Path) -> Result<(RegistryState, bool), TargetConnectorError> {
    let mut state = read_registry(path)?;
    let missing_platform = !state.targets.contains_key("platform");
    let initialized = state.version == LEGACY_REGISTRY_VERSION || missing_platform;
    if missing_platform {
        let platform = prepare_target(TargetAdd {
            allow_offline: false,
            name: "platform".to_owned(),
            url: "https://api.app.zeroshot.sh".to_owned(),
            direct: false,
        })?;
        state.targets.insert(platform.name.clone(), platform);
    }
    Ok((state, initialized))
}

fn read_registry(path: &Path) -> Result<RegistryState, TargetConnectorError> {
    let Some(mut file) = open_registry(path)? else {
        return Ok(RegistryState::default());
    };
    let metadata = file.metadata().map_err(|error| registry_io(path, error))?;
    if metadata.len() > MAX_REGISTRY_BYTES {
        return Err(TargetConnectorError::RegistryTooLarge(diagnostic_path(
            path,
        )));
    }
    let capacity = usize::try_from(metadata.len())
        .map_err(|_| TargetConnectorError::RegistryTooLarge(diagnostic_path(path)))?;
    let mut bytes = Vec::with_capacity(capacity);
    file.read_to_end(&mut bytes)
        .map_err(|error| registry_io(path, error))?;
    let state: RegistryState = serde_json::from_slice(&bytes)
        .map_err(|error| TargetConnectorError::RegistryJson(diagnostic_path(path), error))?;
    validate_registry_state(path, &state)?;
    Ok(state)
}

pub(super) fn open_registry(path: &Path) -> Result<Option<File>, TargetConnectorError> {
    match File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(registry_io(path, error)),
    }
}

fn validate_registry_state(path: &Path, state: &RegistryState) -> Result<(), TargetConnectorError> {
    if !matches!(state.version, REGISTRY_VERSION | LEGACY_REGISTRY_VERSION) {
        return Err(malformed_registry(
            path,
            format!("unsupported target registry version {}", state.version),
        ));
    }
    for (name, target) in &state.targets {
        if name != &target.name
            || validate_target_name(name).is_err()
            || !matches!(normalize_origin(&target.origin), Ok(origin) if origin == target.origin)
            || !valid_uuid(&target.id)
            || !valid_target_access(&target.access)
        {
            return Err(malformed_registry(
                path,
                format!("invalid stored target record {name:?}"),
            ));
        }
    }
    Ok(())
}

fn valid_target_access(access: &TargetAccess) -> bool {
    match access {
        TargetAccess::Hosted { device_token } => valid_uuid(device_token),
        TargetAccess::Direct => true,
    }
}

fn valid_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()
            }
        })
}

fn malformed_registry(path: &Path, message: String) -> TargetConnectorError {
    TargetConnectorError::RegistryJson(
        diagnostic_path(path),
        serde_json::Error::io(std::io::Error::other(message)),
    )
}

#[derive(Debug, thiserror::Error)]
#[error("{path}: {source}", path = .path.display())]
struct RegistryIoContext {
    path: PathBuf,
    #[source]
    source: std::io::Error,
}

fn registry_io(path: &Path, source: std::io::Error) -> TargetConnectorError {
    TargetConnectorError::RegistryIo(std::io::Error::new(
        source.kind(),
        RegistryIoContext {
            path: diagnostic_path(path),
            source,
        },
    ))
}

fn diagnostic_path(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

/// Refuses to replace a symlinked store entry, including a dangling link, so a dotfiles-managed
/// link is never silently swapped for a regular file. The link is inspected without following it.
fn refuse_symlinked_store(path: &Path) -> Result<(), TargetConnectorError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(TargetConnectorError::RegistryIo(
            std::io::Error::other(format!(
                "target registry {} is a symbolic link; writing through a symlinked store is unsupported",
                diagnostic_path(path).display()
            )),
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(registry_io(path, error)),
    }
}

fn write_registry(path: &Path, state: &RegistryState) -> Result<(), TargetConnectorError> {
    refuse_symlinked_store(path)?;
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|error| TargetConnectorError::RegistryJson(diagnostic_path(path), error))?;
    if bytes.len() as u64 > MAX_REGISTRY_BYTES {
        return Err(TargetConnectorError::RegistryTooLarge(diagnostic_path(
            path,
        )));
    }
    write_private_file(path, &bytes)
}

/// Removes the `write_private_file` temporaries that registry saves killed before their rename
/// left beside `path`. They are created, renamed or removed only under the registry lock the caller
/// holds, so every match is abandoned and may still hold device tokens the registry no longer has.
fn remove_abandoned_temporaries(path: &Path) -> Result<(), TargetConnectorError> {
    let prefix = path.with_extension("tmp-");
    let (Some(parent), Some(prefix)) = (prefix.parent(), prefix.file_name()) else {
        return Ok(());
    };
    for entry in std::fs::read_dir(parent).map_err(|error| registry_io(parent, error))? {
        let entry = entry.map_err(|error| registry_io(parent, error))?;
        let abandoned = entry
            .file_name()
            .as_encoded_bytes()
            .strip_prefix(prefix.as_encoded_bytes())
            .is_some_and(|suffix| {
                suffix.len() == 16
                    && suffix
                        .iter()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            });
        if abandoned {
            match std::fs::remove_file(entry.path()) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(registry_io(&entry.path(), error));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

pub(super) fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), TargetConnectorError> {
    let mut suffix = [0_u8; 8];
    getrandom::fill(&mut suffix).map_err(|_| TargetConnectorError::Randomness)?;
    let temporary = path.with_extension(format!("tmp-{}", encode_hex(&suffix)));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    set_private_file_mode(&mut options);
    let result = (|| {
        let mut file = options
            .open(&temporary)
            .map_err(|error| registry_io(&temporary, error))?;
        file.write_all(bytes)
            .map_err(|error| registry_io(&temporary, error))?;
        file.sync_all()
            .map_err(|error| registry_io(&temporary, error))?;
        std::fs::rename(&temporary, path).map_err(|error| registry_io(path, error))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

pub(super) fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut result, "{byte:02x}");
    }
    result
}

pub(super) fn create_private_directory(path: &Path) -> Result<(), TargetConnectorError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    set_private_directory_mode(&mut builder);
    builder
        .create(path)
        .map_err(|error| registry_io(path, error))
}

#[cfg(unix)]
fn set_private_file_mode(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
}

#[cfg(not(unix))]
fn set_private_file_mode(_options: &mut OpenOptions) {}

#[cfg(unix)]
fn set_private_directory_mode(builder: &mut std::fs::DirBuilder) {
    use std::os::unix::fs::DirBuilderExt;
    builder.mode(0o700);
}

#[cfg(not(unix))]
fn set_private_directory_mode(_builder: &mut std::fs::DirBuilder) {}

fn nonempty_env(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

#[cfg(target_os = "windows")]
fn platform_config_root() -> Result<PathBuf, TargetConnectorError> {
    nonempty_env("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or(TargetConnectorError::RegistryPath(
            "LOCALAPPDATA is unavailable",
        ))
}

#[cfg(target_os = "macos")]
fn platform_config_root() -> Result<PathBuf, TargetConnectorError> {
    nonempty_env("HOME")
        .map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
        })
        .ok_or(TargetConnectorError::RegistryPath("HOME is unavailable"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_config_root() -> Result<PathBuf, TargetConnectorError> {
    if let Some(path) = nonempty_env("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(path));
    }
    nonempty_env("HOME")
        .map(|home| PathBuf::from(home).join(".config"))
        .ok_or(TargetConnectorError::RegistryPath("HOME is unavailable"))
}
