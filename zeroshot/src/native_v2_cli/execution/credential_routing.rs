//! Credential placement shared by direct submissions and registered-target schedulers.
//! The public predicates make no I/O calls. The CLI pins the selected routes before dispatch.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use openengine_cluster_protocol::{
    ConnectionKey, EnvironmentVariableName, GitTransportCredentials, NodeRuntimeBinding,
    ResolvedGitRemote, ResolvedSource, RunConnectionRequirements, RunConnectionValues,
    RunSubmission, RuntimeLane, Sha256Digest, StaticConnectionValues, TargetExecutionCapabilities,
    TargetRunRequest,
};
use serde::{Deserialize, Serialize};

use crate::native_v2_cli::{
    NativeV2CliError, image_login_compatible, local::connections, support::invalid,
};
use crate::native_v2_platform::submission_digest;

use super::submission::{
    GitHubTokenScope, select_connection_requirements, read_github_token, validate_github_token,
};
use super::{CliExecutionContext, NativeV2CliBackend, RunResumeCommand};

type Fields = BTreeSet<EnvironmentVariableName>;
type Requirements = BTreeMap<ConnectionKey, Fields>;

/// Whether this execution lane may keep its authored access instead of adding provider defaults.
/// An image login is usable only for a compatible, unconfigured binding.
#[must_use]
pub fn prefers_target_login(
    target: &TargetExecutionCapabilities,
    binding: &NodeRuntimeBinding,
    default: &RuntimeLane,
) -> bool {
    let NodeRuntimeBinding::Agent { lane, .. } = binding else {
        return false;
    };
    target.supports_login(lane.as_ref().unwrap_or(default))
        && (!target.contained || image_login_compatible(binding, default))
}

/// The implicit GitHub checkout uses only this one credential, independently of delivery.
#[must_use]
pub fn target_owns_checkout(target: &TargetExecutionCapabilities) -> bool {
    github_fields().is_ok_and(|(key, token)| target.supplies(&key, &Fields::from([token])))
}

pub(super) fn github_checkout(source: &ResolvedSource) -> bool {
    crate::native_v2_candidate::is_github_com_source(source)
        && source.remote.as_ref().is_none_or(|remote| {
            remote.connection.is_none() && remote.url.as_str().starts_with("https://github.com/")
        })
}

pub(super) fn github_fields() -> Result<(ConnectionKey, EnvironmentVariableName), NativeV2CliError>
{
    let key = ConnectionKey::new("github").map_err(|e| invalid(&e.to_string()))?;
    let token = EnvironmentVariableName::new("GH_TOKEN").map_err(|e| invalid(&e.to_string()))?;
    Ok((key, token))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Checkout {
    Saved,
    Target,
}

/// Authorization for one immutable direct submission. This document must never contain values.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DirectCredentials {
    registration_id: String,
    contained: bool,
    submission: Sha256Digest,
    store: Option<PathBuf>,
    saved: Requirements,
    target: Requirements,
    logins: BTreeSet<RuntimeLane>,
    checkout: Option<Checkout>,
}

pub(super) struct Routes {
    pub(super) registration_id: String,
    pub(super) contained: bool,
    pub(super) store: PathBuf,
    pub(super) saved: Requirements,
    pub(super) target: Requirements,
    pub(super) logins: BTreeSet<RuntimeLane>,
    pub(super) checkout: Option<Checkout>,
}

fn digest(submission: &RunSubmission) -> Result<Sha256Digest, NativeV2CliError> {
    submission_digest(submission)
        .map_err(|_| invalid("could not freeze direct credential requirements"))
}

fn invalid_grant() -> NativeV2CliError {
    invalid("direct credential routes no longer match this submission")
}

fn check_fields(requirements: &Requirements) -> Result<(), NativeV2CliError> {
    if requirements
        .values()
        .flatten()
        .any(|name| name.as_str().eq_ignore_ascii_case("ZEROSHOT_API_KEY"))
    {
        return Err(invalid(
            "target authentication cannot be used as a run connection",
        ));
    }
    Ok(())
}

impl DirectCredentials {
    pub(crate) fn registration_id(&self) -> &str {
        &self.registration_id
    }

    pub(super) fn freeze(
        submission: &RunSubmission,
        routes: Routes,
    ) -> Result<Self, NativeV2CliError> {
        let Routes {
            registration_id,
            contained,
            store,
            saved,
            target,
            logins,
            checkout,
        } = routes;
        let needs_store = !saved.is_empty() || checkout == Some(Checkout::Saved);
        Ok(Self {
            registration_id,
            contained,
            submission: digest(submission)?,
            store: needs_store.then_some(store),
            saved,
            target,
            logins,
            checkout,
        })
    }

    fn read(&self, requirements: Requirements) -> Result<RunConnectionValues, NativeV2CliError> {
        if requirements.is_empty() {
            return Ok(RunConnectionValues::new());
        }
        let root = self
            .store
            .as_deref()
            .filter(|root| root.is_absolute())
            .ok_or_else(invalid_grant)?;
        check_fields(&requirements)?;
        connections::read_selected(root, requirements)
    }

    fn validate(
        &self,
        request: &TargetRunRequest,
        capabilities: &TargetExecutionCapabilities,
    ) -> Result<(), NativeV2CliError> {
        let required = request.submission.connection_requirements();
        if self.submission != digest(&request.submission)?
            || request.connection_resolver.is_some()
            || request.upstream_proxy.is_some()
            || request.checkout_connection.is_some()
            || request.github_token_checkout_only
            || (self.checkout.is_some()
                && (request.github_token.is_some()
                    || request.git_credentials.is_some()
                    || !request
                        .submission
                        .source
                        .as_ref()
                        .is_some_and(github_checkout)))
            || self.saved.len() + self.target.len() + request.connections.len() != required.len()
            || required.iter().any(|(key, fields)| {
                self.saved.get(key) != Some(fields)
                    && self.target.get(key) != Some(fields)
                    && !request
                        .connections
                        .get(key)
                        .is_some_and(|values| values.as_map().keys().eq(fields.iter()))
            })
        {
            return Err(invalid_grant());
        }
        check_fields(&required)?;
        if (!self.logins.is_empty() && self.contained != capabilities.contained)
            || self
                .logins
                .iter()
                .any(|lane| !capabilities.supports_login(lane))
            || self
                .target
                .iter()
                .any(|(key, fields)| !capabilities.supplies(key, fields))
            || (self.checkout == Some(Checkout::Target) && !target_owns_checkout(capabilities))
        {
            return Err(invalid(
                "this target no longer advertises the selected login or connection",
            ));
        }
        Ok(())
    }

    /// Apply only to a fresh, transient envelope after checking the original target registration.
    /// Read all saved fields in one store snapshot, including a checkout-only token, if selected.
    pub(crate) fn materialize(
        &self,
        request: &mut TargetRunRequest,
        capabilities: &TargetExecutionCapabilities,
    ) -> Result<(), NativeV2CliError> {
        self.validate(request, capabilities)?;
        let (github, token) = github_fields()?;
        let mut requirements = self.saved.clone();
        if self.checkout == Some(Checkout::Saved) {
            requirements
                .entry(github.clone())
                .or_default()
                .insert(token.clone());
        }
        let mut values = self.read(requirements)?;
        if self.checkout == Some(Checkout::Saved) {
            let selected = values.remove(&github).ok_or_else(invalid_grant)?;
            let value = selected.as_map().get(&token).ok_or_else(invalid_grant)?;
            request.github_token = Some(validate_github_token(value.clone())?);
            request.github_token_checkout_only = true;
            if let Some(fields) = self.saved.get(&github) {
                values.insert(github, project(&selected, fields)?);
            }
        } else if self.checkout == Some(Checkout::Target) {
            request.checkout_connection = Some(github);
        }
        if let Some(remote) = request
            .submission
            .source
            .as_ref()
            .and_then(|source| source.remote.as_ref())
            && let Some(key) = remote.connection.as_ref()
            && let Some(selected) = values.get(key)
        {
            if request.git_credentials.is_some() {
                return Err(invalid_grant());
            }
            request.git_credentials = Some(git_projection(remote, selected)?);
        }
        request.connections.extend(values);
        Ok(())
    }

    /// The backend already proved the successor's declarations. A successor may drop fields,
    /// but it cannot acquire additional store authority through a replacement runtime.
    pub(super) fn resume(
        &self,
        requirements: &mut RunConnectionRequirements,
        forward_github_token: bool,
    ) -> Result<RunConnectionValues, NativeV2CliError> {
        let mut selected = Requirements::new();
        for (key, names) in &self.saved {
            // On an explicit --forward-gh-token, the entire key must come from this shell.
            if forward_github_token
                && requirements
                    .get(key)
                    .is_some_and(|fields| fields.iter().any(|field| field.as_str() == "GH_TOKEN"))
            {
                continue;
            }
            if let Some(fields) = requirements.remove(key) {
                let fields: Fields = fields.into_iter().collect();
                if !fields.is_subset(names) {
                    return Err(invalid_grant());
                }
                selected.insert(key.clone(), fields);
            }
        }
        for (key, names) in &self.target {
            if let Some(fields) = requirements.remove(key)
                && !fields.iter().all(|name| names.contains(name))
            {
                return Err(invalid_grant());
            }
        }
        self.read(selected)
    }
}

fn project(
    values: &StaticConnectionValues,
    fields: &Fields,
) -> Result<StaticConnectionValues, NativeV2CliError> {
    let selected = fields
        .iter()
        .map(|field| {
            values
                .as_map()
                .get(field)
                .map(|value| (field.clone(), value.clone()))
                .ok_or_else(invalid_grant)
        })
        .collect::<Result<_, _>>()?;
    StaticConnectionValues::new(selected).map_err(|_| invalid_grant())
}

fn git_projection(
    remote: &ResolvedGitRemote,
    values: &StaticConnectionValues,
) -> Result<GitTransportCredentials, NativeV2CliError> {
    let fields = remote
        .connection_requirements()
        .into_values()
        .next()
        .ok_or_else(invalid_grant)?;
    GitTransportCredentials::from_connection_values(&project(values, &fields)?)
        .map_err(|_| invalid_grant())?
        .ok_or_else(invalid_grant)
}

/// Local Git lookups can use this exact source binding before a run is submitted.
pub(super) fn lookup_git(
    store: &Path,
    remote: &ResolvedGitRemote,
) -> Result<Option<GitTransportCredentials>, NativeV2CliError> {
    let Some(key) = remote.connection.as_ref() else {
        return Ok(None);
    };
    let mut selected = connections::read_selected(store, remote.connection_requirements())?;
    let values = selected.remove(key).ok_or_else(invalid_grant)?;
    git_projection(remote, &values).map(Some)
}

pub(super) fn resume_credentials<B: NativeV2CliBackend>(
    command: &RunResumeCommand,
    mut requirements: openengine_cluster_protocol::RunConnectionRequirements,
    source: Option<&openengine_cluster_protocol::ResolvedSource>,
    context: &CliExecutionContext<'_, B>,
) -> Result<
    (
        openengine_cluster_protocol::RunConnectionValues,
        Option<String>,
    ),
    NativeV2CliError,
> {
    let scope = GitHubTokenScope::new(command.run.target.is_some(), command.forward_github_token);
    // This function is called only after authorization. Legacy grants have no saved-store route.
    let saved = if let Some(target) = command.run.target.as_deref()
        && let Some(grant) = context
            .backend
            .direct_credentials_for_resume(target, &command.run.run_id)?
    {
        grant.resume(&mut requirements, command.forward_github_token)?
    } else {
        Default::default()
    };
    // Direct targets require the effective authorized declarations. Name the forwarding
    // flag before selecting credentials when those declarations include GH_TOKEN.
    if scope == GitHubTokenScope::Withheld
        && requirements
            .values()
            .flatten()
            .any(|field| field.as_str() == "GH_TOKEN")
    {
        return Err(NativeV2CliError::Usage(
            "this run's retained connections need GH_TOKEN; pass --forward-gh-token to send it"
                .to_owned(),
        ));
    }
    let mut connections =
        select_connection_requirements(requirements, scope.outbound(context.environment))?;
    connections.extend(saved);
    let github_token = if scope == GitHubTokenScope::Local {
        read_github_token(context.environment)?
    } else {
        let github_com = source.is_some_and(crate::native_v2_candidate::is_github_com_source);
        // The opt-in always requires a valid GH_TOKEN; only GitHub.com sources carry it in the
        // legacy request field.
        scope
            .forwarded_token(context.environment)?
            .filter(|_| github_com)
    };
    Ok((connections, github_token))
}
