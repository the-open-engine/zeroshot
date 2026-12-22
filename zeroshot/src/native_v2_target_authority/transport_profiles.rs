//! Standalone aliases over the UI's one locked catalog. Hosted profile policy stays host-owned.
use openengine_cluster_protocol::{
    RunProfileDefaultRequest, RunProfileListRequest, RunProfileListResult, RunProfileRunRequest,
    RunProfileScope, RunProfileSelector, RunProfileSetRequest, RunSubmission, Sha256Digest,
    TargetRunProfileRoutes, TargetRunProfilesDiscovery, TargetRunReceipt, RUN_PROFILES_KIND,
    is_canonical_uuid_v7,
};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use super::{NativeV2TargetServer, TargetAuthorityError, TargetRunRequest};
use super::http::{HttpRequest, HttpResponse, not_found_response, run_error_response};
use crate::native_v2_cli::LocalRunProfileStore;

const BASE_PATH: &str = "/native-v2/profiles";
const MAX_PROFILE_BYTES: usize = 2 * 1024 * 1024;

pub(super) fn is_profile_path(path: &str) -> bool {
    path.strip_prefix(BASE_PATH)
        .is_some_and(|tail| tail.starts_with('/'))
}

impl NativeV2TargetServer {
    pub(super) fn profile_discovery(&self) -> Option<TargetRunProfilesDiscovery> {
        self.ui.as_ref()?.target_profiles.as_ref()?;
        if !self.target.factory.supports_profile_submissions() {
            return None;
        }
        let mut origin = url::Url::parse(&self.oecp_endpoint).ok()?;
        let scheme = if origin.scheme() == "wss" {
            "https"
        } else {
            "http"
        };
        origin.set_scheme(scheme).ok()?;
        Some(TargetRunProfilesDiscovery {
            kind: RUN_PROFILES_KIND.to_owned(),
            base_url: origin.origin().ascii_serialization(),
            route_templates: TargetRunProfileRoutes {
                list: format!("{BASE_PATH}/list"),
                show: format!("{BASE_PATH}/show"),
                set: format!("{BASE_PATH}/set"),
                delete: format!("{BASE_PATH}/delete"),
                default: format!("{BASE_PATH}/default"),
                run: format!("{BASE_PATH}/run"),
            },
        })
    }

    pub(super) async fn handle_profile(&self, request: HttpRequest) -> HttpResponse {
        let Some(ui) = self
            .ui
            .as_ref()
            .filter(|_| self.profile_discovery().is_some())
        else {
            return not_found_response();
        };
        // Apply the browser's origin rules here too; the CLI needs no browser workspace token.
        let mut headers = axum::http::HeaderMap::new();
        for name in ["host", "origin", "sec-fetch-site", "content-type"] {
            if request.head.has_header(name) {
                let Some(value) = request
                    .head
                    .header_exact(name)
                    .and_then(|value| axum::http::HeaderValue::from_str(value).ok())
                else {
                    return HttpResponse::problem(
                        403,
                        "origin_rejected",
                        "profile origin rejected",
                    );
                };
                headers.insert(name, value);
            }
        }
        if !ui.accepts_profile_headers(&headers) {
            return HttpResponse::problem(403, "origin_rejected", "profile origin rejected");
        }
        if headers
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            != Some("application/json")
        {
            return HttpResponse::problem(415, "json_required", "send an application/json request");
        }
        let store = ui
            .target_profiles
            .as_ref()
            .expect("profile capability has a store")
            .clone();
        match self.profile_operation(store, &request).await {
            Ok(response) => response,
            Err(error) => run_error_response(error),
        }
    }

    async fn profile_operation(
        &self,
        store: LocalRunProfileStore,
        request: &HttpRequest,
    ) -> Result<HttpResponse, TargetAuthorityError> {
        if request.path != format!("{BASE_PATH}/run") && request.body.len() > MAX_PROFILE_BYTES {
            return Err(TargetAuthorityError::invalid(
                "profile request exceeds the 2 MiB limit",
            ));
        }
        let path = request.path.strip_prefix(BASE_PATH).unwrap_or("");
        match path {
            "/list" => {
                let input: RunProfileListRequest = decode(&request.body)?;
                let mut result = blocking(move || store.list(input)).await?;
                if !result.problems.is_empty() {
                    return Err(TargetAuthorityError::invalid(
                        "profile catalog has malformed metadata",
                    ));
                }
                for profile in &mut result.profiles {
                    profile.scope = RunProfileScope::Org;
                }
                reply(
                    &RunProfileListResult {
                        profiles: result.profiles,
                    },
                    64 * 1024,
                )
            }
            "/show" => {
                let input: RunProfileSelector = decode(&request.body)?;
                let mut profile = blocking(move || store.show(input)).await?;
                profile.scope = RunProfileScope::Org;
                reply(&profile, 4 * 1024 * 1024)
            }
            "/set" => {
                let input: RunProfileSetRequest = decode(&request.body)?;
                super::super::require_binding_support(
                    &input.runtime,
                    self.target.factory.supports_script_bindings(),
                    self.target.factory.supports_postmortem_runtime(),
                )?;
                crate::workspace::validate_profile_with_harnesses(
                    &input.graph,
                    &input.runtime,
                    &self.target.controller().await?.harnesses,
                )
                .await
                .map_err(|error| TargetAuthorityError::invalid(error.message))?;
                let mut result = blocking(move || store.set(input)).await?;
                result.profile.scope = RunProfileScope::Org;
                reply(&result, 4 * 1024 * 1024)
            }
            "/delete" => {
                let input: RunProfileSelector = decode(&request.body)?;
                reply(&blocking(move || store.delete(input)).await?, 64 * 1024)
            }
            "/default" => {
                let input: RunProfileDefaultRequest = decode(&request.body)?;
                let mut result = blocking(move || store.set_default(input)).await?;
                result.scope = RunProfileScope::Org;
                reply(&result, 64 * 1024)
            }
            "/run" => {
                let mut value: serde_json::Value =
                    openengine_cluster_protocol::bounded_json_from_slice(&request.body).map_err(
                        |_| TargetAuthorityError::invalid("profile run request is malformed"),
                    )?;
                let selector = value.get_mut("profile").ok_or_else(|| {
                    TargetAuthorityError::invalid("profile run request is malformed")
                })?;
                normalize_scope(selector)?;
                let input: RunProfileRunRequest = serde_json::from_value(value).map_err(|_| {
                    TargetAuthorityError::invalid("profile run request is malformed")
                })?;
                reply(
                    &self.target.submit_profile_from_store(input, store).await?,
                    64 * 1024,
                )
            }
            _ => Ok(not_found_response()),
        }
    }
}

fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, TargetAuthorityError> {
    let mut value = openengine_cluster_protocol::bounded_json_from_slice(body)
        .map_err(|_| TargetAuthorityError::invalid("profile request is malformed"))?;
    normalize_scope(&mut value)?;
    serde_json::from_value(value)
        .map_err(|_| TargetAuthorityError::invalid("profile request is malformed"))
}

fn normalize_scope(value: &mut serde_json::Value) -> Result<(), TargetAuthorityError> {
    let object = value
        .as_object_mut()
        .ok_or_else(|| TargetAuthorityError::invalid("profile request is malformed"))?;
    if object
        .get("scope")
        .is_some_and(|scope| scope != "user" && scope != "org")
    {
        return Err(TargetAuthorityError::invalid(
            "profile scope must be user or org",
        ));
    }
    object.insert("scope".to_owned(), "user".into());
    Ok(())
}

async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, crate::native_v2_cli::NativeV2CliError> + Send + 'static,
) -> Result<T, TargetAuthorityError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| TargetAuthorityError::unavailable("profile storage task failed"))?
        .map_err(|error| TargetAuthorityError::invalid(error.to_string()))
}

fn reply(value: &impl Serialize, limit: usize) -> Result<HttpResponse, TargetAuthorityError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| TargetAuthorityError::invalid("profile response is malformed"))?;
    if bytes.len() > limit {
        return Err(TargetAuthorityError::invalid(
            "profile response exceeds its byte limit",
        ));
    }
    Ok(HttpResponse::private_json(200, value))
}

impl super::NativeV2TargetAuthority {
    async fn submit_profile_from_store(
        &self,
        request: RunProfileRunRequest,
        store: LocalRunProfileStore,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        if request.requests.is_some() {
            return Err(TargetAuthorityError::invalid(
                "private request routing requires an authenticated hosted invoker",
            ));
        }
        if !is_canonical_uuid_v7(&request.run_id) {
            return Err(TargetAuthorityError::invalid(
                "target run ID must be a canonical UUIDv7",
            ));
        }
        let digest = profile_digest(&request)?;
        let _turn = self.submission_turn.lock().await;
        let controller = self.controller().await?;
        let receipt = if let Some(receipt) = controller
            .resolve_profile_submission(&request.submission_key, &digest, &request.initial_input)
            .await
            .map_err(crate::native_v2_hosting::project_platform_error)?
        {
            TargetRunReceipt {
                current_part_id: receipt.run_id.clone(),
                run_id: receipt.run_id,
            }
        } else {
            let selector = request.profile.clone();
            let profile = blocking(move || store.show(selector)).await?;
            super::super::require_binding_support(
                &profile.runtime,
                self.factory.supports_script_bindings(),
                self.factory.supports_postmortem_runtime(),
            )?;
            let submission = RunSubmission {
                profile_name: request.profile_name,
                environment_name: request.environment_name,
                title: request.title,
                graph: profile.graph,
                runtime: profile.runtime,
                initial_input: request.initial_input,
                environment: request.environment,
                workspace: request.workspace,
                source: request.source,
                context_sources: request.context_sources,
                submission_key: request.submission_key,
            };
            self.factory
                .submit_profile(
                    &controller,
                    TargetRunRequest {
                        github_token_checkout_only: false,
                        requests: None,
                        run_id: request.run_id,
                        submission,
                        connections: request.connections,
                        github_token: request.github_token,
                        git_credentials: request.git_credentials,
                        connection_resolver: None,
                        commit_identity: None,
                        commit_co_author: None,
                    },
                    digest,
                )
                .await?
        };
        Self::public_receipt(&controller, &receipt.run_id).await
    }
}

fn profile_digest(request: &RunProfileRunRequest) -> Result<Sha256Digest, TargetAuthorityError> {
    let mut value = serde_json::to_value(request)
        .map_err(|_| TargetAuthorityError::invalid("profile request identity is malformed"))?;
    let object = value.as_object_mut().expect("profile request is an object");
    for key in [
        "runId",
        "profileName",
        "environmentName",
        "connections",
        "githubToken",
        "gitCredentials",
    ] {
        object.remove(key);
    }
    let mut digest = Sha256::new();
    digest.update(b"zeroshot/standalone-profile/v1\0");
    digest.update(
        serde_json::to_vec(&value)
            .map_err(|_| TargetAuthorityError::invalid("profile request identity is malformed"))?,
    );
    Sha256Digest::new(format!("{:x}", digest.finalize()))
        .map_err(|_| TargetAuthorityError::invalid("profile request identity is malformed"))
}
