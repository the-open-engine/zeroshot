//! Authenticated read-only client for hosted Platform factories and their executions.

use std::collections::BTreeMap;

use futures_util::future::join_all;
use openengine_cluster_protocol::{RunProfile, RunProfileName, RunProfileScope, RunProfileSelector};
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
    pub profiles: BTreeMap<(String, String), RunProfile>,
    pub executions: BTreeMap<String, Vec<HostedFactoryExecution>>,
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

impl TargetHttpControlAuthority {
    async fn fetch_scope_factories(
        &self,
        origin: &reqwest::Url,
        access: &AccessToken,
        scope: &'static str,
    ) -> Result<Vec<HostedFactoryRecord>, TargetAuthorityError> {
        let url = workspace_url(origin, &["native-v2", "workspaces", scope, "factories"])?;
        let envelope: FactoryListEnvelope = self
            .hosted_get_json(
                (url, access),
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
        origin: &reqwest::Url,
        access: &AccessToken,
        scope: &str,
        factory_id: &str,
    ) -> Vec<HostedFactoryExecution> {
        let Ok(url) = workspace_url(
            origin,
            &[
                "native-v2",
                "workspaces",
                scope,
                "factories",
                factory_id,
                "executions",
            ],
        ) else {
            return Vec::new();
        };
        let Ok(envelope) = self
            .hosted_get_json::<ExecutionListEnvelope>(
                (url, access),
                "hosted factory executions",
                MAX_EXECUTIONS_RESPONSE_BYTES,
            )
            .await
        else {
            return Vec::new();
        };
        envelope.executions
    }

    async fn fetch_profile(
        &self,
        show_url: &reqwest::Url,
        access: &AccessToken,
        scope: RunProfileScope,
        name: &str,
    ) -> Option<RunProfile> {
        let profile_name = RunProfileName::new(name.to_owned()).ok()?;
        let selector = RunProfileSelector {
            scope,
            name: profile_name,
        };
        let request = self
            .authorized(self.client.post(show_url.clone()), access)
            .ok()?
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store")
            .json(&selector);
        self.hosted_json(
            (request, access),
            "hosted profile show",
            Some(MAX_PROFILE_RESPONSE_BYTES),
        )
        .await
        .ok()
    }

    /// Fetch org + user hosted Platform factories, their referenced profiles, and recent executions.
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

        let (org_result, user_result) = tokio::join!(
            self.fetch_scope_factories(&origin, &access, "org"),
            self.fetch_scope_factories(&origin, &access, "user"),
        );

        let mut factories = Vec::new();
        let mut first_error = None;
        for result in [org_result, user_result] {
            match result {
                Ok(items) => factories.extend(items),
                Err(error) if first_error.is_none() => first_error = Some(error),
                Err(_) => {}
            }
        }
        if factories.is_empty()
            && let Some(error) = first_error
        {
            return Err(error);
        }

        let unique_profiles: BTreeMap<(String, String), RunProfileScope> = factories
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
        let profile_futs = unique_profiles
            .into_iter()
            .map(|((scope_str, name), scope)| {
                let access = &access;
                async move {
                    let loaded = match show_url {
                        Some(url) => self.fetch_profile(url, access, scope, &name).await,
                        None => None,
                    };
                    ((scope_str, name), loaded)
                }
            });

        let exec_futs = factories.iter().map(|factory| {
            let id = factory.id.clone();
            let scope = factory.scope.clone();
            let origin = &origin;
            let access = &access;
            async move {
                let items = self
                    .fetch_factory_executions(origin, access, &scope, &id)
                    .await;
                (id, items)
            }
        });

        let (profile_results, exec_results) =
            tokio::join!(join_all(profile_futs), join_all(exec_futs));

        let profiles = profile_results
            .into_iter()
            .filter_map(|(key, profile)| Some((key, profile?)))
            .collect();
        let executions = exec_results.into_iter().collect();

        Ok(HostedFactoriesSnapshot {
            factories,
            profiles,
            executions,
        })
    }
}
