//! Authenticated read-only client for hosted Platform factories and their executions.

use std::collections::{BTreeMap, BTreeSet};

use futures_util::future::join_all;
use openengine_cluster_protocol::{
    GraphNode, RunProfile, RunProfileName, RunProfileScope, RunProfileSelector,
};
use openengine_cluster_server::graph_verifier::graph_node_children;
use reqwest::header::{ACCEPT, CACHE_CONTROL};
use serde::Deserialize;
use serde_json::Value;

use super::access::AccessToken;
use super::contract::parse_origin;
use super::TargetHttpControlAuthority;
use crate::native_v2_target::{TargetAccess, TargetAuthorityError, TargetRecord};

const MAX_FACTORIES_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_EXECUTIONS_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_PROFILE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_PROFILE_IMPORT_DEPTH: usize = 8;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedFactoryRecord {
    pub id: String,
    pub scope: String,
    pub name: String,
    pub configuration: HostedFactoryConfiguration,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedFactoryConfiguration {
    pub profile: HostedFactoryProfileRef,
    pub workspace: HostedFactoryWorkspace,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedFactoryProfileRef {
    pub scope: RunProfileScope,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HostedFactoryWorkspace {
    Managed,
    Repository(HostedRepositoryWorkspace),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum HostedRepositoryWorkspace {
    Scoped {
        selection: HostedRepositorySelection,
        branch: String,
    },
    Legacy {
        name: String,
        branch: String,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedRepositorySelection {
    pub repository: HostedRepositoryRef,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedRepositoryRef {
    pub provider: String,
    pub base_url: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedFactoryExecution {
    pub run_id: String,
    #[serde(default)]
    pub start_kind: Option<String>,
    #[serde(default)]
    pub trigger_name: Option<String>,
    #[serde(default)]
    pub resource_url: Option<String>,
    pub submitted_at: String,
    #[serde(default)]
    pub duration_ms: Option<i64>,
    pub status: Value,
}

#[derive(Debug, Clone, Default)]
pub struct HostedFactoriesSnapshot {
    pub factories: Vec<HostedFactoryRecord>,
    /// Scopes whose factory listing succeeded, including successful empty listings.
    pub succeeded_scopes: BTreeSet<String>,
    pub profiles: BTreeMap<(String, String), RunProfile>,
    pub executions: BTreeMap<String, Vec<HostedFactoryExecution>>,
    pub errors: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct FactoryListEnvelope {
    #[serde(default)]
    factories: Vec<FactoryListEntry>,
}

#[derive(Deserialize)]
struct FactoryListEntry {
    factory: HostedFactoryRecord,
}

#[derive(Deserialize)]
struct ExecutionListEnvelope {
    #[serde(default)]
    executions: Vec<HostedFactoryExecution>,
}

struct HostedEndpoint<'a> {
    origin: &'a reqwest::Url,
    access: &'a AccessToken,
}

fn scope_key(scope: RunProfileScope) -> &'static str {
    match scope {
        RunProfileScope::Org => "org",
        RunProfileScope::User => "user",
    }
}

fn workspace_url(
    origin: &reqwest::Url,
    segments: &[&str],
) -> Result<reqwest::Url, TargetAuthorityError> {
    let mut url = origin.clone();
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| TargetAuthorityError::new("target origin cannot be a base URL"))?;
        path.clear();
        for segment in segments {
            path.push(segment);
        }
    }
    Ok(url)
}

fn collect_imported_profile_names(node: &GraphNode, names: &mut BTreeSet<String>) {
    if let GraphNode::Profile(imported) = node {
        names.insert(imported.profile.as_str().to_owned());
    }
    for child in graph_node_children(node) {
        collect_imported_profile_names(child, names);
    }
}

impl TargetHttpControlAuthority {
    async fn fetch_scope_factories(
        &self,
        endpoint: &HostedEndpoint<'_>,
        scope: &'static str,
    ) -> Result<Vec<HostedFactoryRecord>, TargetAuthorityError> {
        let url = workspace_url(
            endpoint.origin,
            &["native-v2", "workspaces", scope, "factories"],
        )?;
        let envelope: FactoryListEnvelope = self
            .hosted_get_json(
                (self.client.get(url), endpoint.access),
                "hosted factory list",
                MAX_FACTORIES_RESPONSE_BYTES,
            )
            .await?;
        Ok(envelope
            .factories
            .into_iter()
            .map(|entry| entry.factory)
            .collect())
    }

    async fn fetch_factory_executions(
        &self,
        endpoint: &HostedEndpoint<'_>,
        factory: &HostedFactoryRecord,
    ) -> Result<Vec<HostedFactoryExecution>, TargetAuthorityError> {
        let url = workspace_url(
            endpoint.origin,
            &[
                "native-v2",
                "workspaces",
                &factory.scope,
                "factories",
                &factory.id,
                "executions",
            ],
        )?;
        let envelope: ExecutionListEnvelope = self
            .hosted_get_json(
                (self.client.get(url), endpoint.access),
                "hosted factory executions",
                MAX_EXECUTIONS_RESPONSE_BYTES,
            )
            .await?;
        Ok(envelope.executions)
    }

    async fn fetch_profile(
        &self,
        show_url: &reqwest::Url,
        access: &AccessToken,
        profile_ref: &HostedFactoryProfileRef,
    ) -> Result<RunProfile, TargetAuthorityError> {
        let profile_name = RunProfileName::new(profile_ref.name.clone())
            .map_err(|_| TargetAuthorityError::new("factory references an invalid profile name"))?;
        let selector = RunProfileSelector {
            scope: profile_ref.scope,
            name: profile_name,
        };
        let request = self
            .authorized(self.client.post(show_url.clone()), access)?
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store")
            .json(&selector);
        self.hosted_json(
            (request, access),
            "hosted profile show",
            Some(MAX_PROFILE_RESPONSE_BYTES),
        )
        .await
    }

    async fn fetch_profile_batch(
        &self,
        show_url: Option<&reqwest::Url>,
        access: &AccessToken,
        requested: BTreeMap<(String, String), RunProfileScope>,
    ) -> BTreeMap<(String, String), Result<RunProfile, TargetAuthorityError>> {
        let futs = requested.into_iter().map(|((scope_str, name), scope)| {
            let profile_ref = HostedFactoryProfileRef {
                scope,
                name: name.clone(),
            };
            async move {
                let result = match show_url {
                    Some(url) => self.fetch_profile(url, access, &profile_ref).await,
                    None => Err(TargetAuthorityError::new(
                        "target does not advertise run profile inspection",
                    )),
                };
                ((scope_str, name), result)
            }
        });
        join_all(futs).await.into_iter().collect()
    }

    /// Fetch org + user hosted Platform factories, their referenced profiles (including nested
    /// saved-profile imports), and recent executions.
    pub async fn hosted_factories_snapshot(
        &self,
        target: &TargetRecord,
    ) -> Result<HostedFactoriesSnapshot, TargetAuthorityError> {
        if matches!(target.access, TargetAccess::Direct) {
            return Err(TargetAuthorityError::new(
                "direct targets do not expose hosted Platform factories",
            ));
        }
        let origin = parse_origin(&target.origin)?;
        let (auth, controller) = self.descriptors(target).await?;
        let access = self
            .access_token(target, &auth, &controller.audience)
            .await?;
        let endpoint = HostedEndpoint {
            origin: &origin,
            access: &access,
        };

        let (org_result, user_result) = tokio::join!(
            self.fetch_scope_factories(&endpoint, "org"),
            self.fetch_scope_factories(&endpoint, "user"),
        );

        let mut factories = Vec::new();
        let mut succeeded_scopes = BTreeSet::new();
        let mut first_error = None;
        for (scope, result) in [("org", org_result), ("user", user_result)] {
            match result {
                Ok(items) => {
                    succeeded_scopes.insert(scope.to_owned());
                    factories.extend(items);
                }
                Err(error) if first_error.is_none() => first_error = Some(error),
                Err(_) => {}
            }
        }
        if succeeded_scopes.is_empty()
            && let Some(error) = first_error
        {
            return Err(error);
        }

        let initial_profiles: BTreeMap<(String, String), RunProfileScope> = factories
            .iter()
            .map(|factory| {
                let scope = factory.configuration.profile.scope;
                (
                    (
                        scope_key(scope).to_owned(),
                        factory.configuration.profile.name.clone(),
                    ),
                    scope,
                )
            })
            .collect();

        let show_url = controller.run_profiles.as_ref().map(|routes| &routes.show);
        let exec_futs = factories.iter().map(|factory| {
            let endpoint = &endpoint;
            async move {
                (
                    factory.id.clone(),
                    self.fetch_factory_executions(endpoint, factory).await,
                )
            }
        });

        let (initial_profile_results, exec_results) = tokio::join!(
            self.fetch_profile_batch(show_url, &access, initial_profiles),
            join_all(exec_futs),
        );

        let mut profiles: BTreeMap<(String, String), RunProfile> = BTreeMap::new();
        let mut profile_errors: BTreeMap<(String, String), String> = BTreeMap::new();
        let mut frontier: Vec<(RunProfileScope, RunProfile)> = Vec::new();
        for (key, result) in initial_profile_results {
            match result {
                Ok(profile) => {
                    frontier.push((profile.scope, profile.clone()));
                    profiles.insert(key, profile);
                }
                Err(error) => {
                    profile_errors.insert(key, error.to_string());
                }
            }
        }

        for _ in 0..MAX_PROFILE_IMPORT_DEPTH {
            let mut next_requested: BTreeMap<(String, String), RunProfileScope> = BTreeMap::new();
            for (scope, profile) in frontier.drain(..) {
                let mut imports = BTreeSet::new();
                collect_imported_profile_names(&profile.graph.root, &mut imports);
                for name in imports {
                    let key = (scope_key(scope).to_owned(), name);
                    if !profiles.contains_key(&key) && !profile_errors.contains_key(&key) {
                        next_requested.insert(key, scope);
                    }
                }
            }
            if next_requested.is_empty() {
                break;
            }
            let batch = self
                .fetch_profile_batch(show_url, &access, next_requested)
                .await;
            for (key, result) in batch {
                match result {
                    Ok(profile) => {
                        frontier.push((profile.scope, profile.clone()));
                        profiles.insert(key, profile);
                    }
                    Err(error) => {
                        profile_errors.insert(key, error.to_string());
                    }
                }
            }
        }

        let mut executions = BTreeMap::new();
        let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (factory_id, result) in exec_results {
            match result {
                Ok(items) => {
                    executions.insert(factory_id, items);
                }
                Err(error) => {
                    errors
                        .entry(factory_id)
                        .or_default()
                        .push(format!("executions unavailable: {error}"));
                }
            }
        }
        for factory in &factories {
            let key = (
                scope_key(factory.configuration.profile.scope).to_owned(),
                factory.configuration.profile.name.clone(),
            );
            if let Some(error) = profile_errors.get(&key) {
                errors
                    .entry(factory.id.clone())
                    .or_default()
                    .push(format!("profile '{}' unavailable: {error}", key.1));
            }
        }

        Ok(HostedFactoriesSnapshot {
            factories,
            succeeded_scopes,
            profiles,
            executions,
            errors,
        })
    }
}
