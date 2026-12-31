//! Optional human administration on a hosted controller. Discovery opts into a
//! versioned set of same-origin routes, never a runner-supplied destination.
use openengine_cluster_protocol::RunProfileScope;
use reqwest::header::{ACCEPT, CACHE_CONTROL, CONTENT_RANGE, HeaderValue};
use reqwest::{RequestBuilder, StatusCode, Url};
use serde_json::{Value, json};
use zeroshot_engine::native_v2_cli::{ManagementRequest, ManagementResponse};

use super::access::AccessToken;
use super::contract::{
    authority_error, http_error, read_json_with_limit, same_origin_path,
    validate_controller_discovery,
};
use super::{
    DiscoveryExtension, TargetAccess, TargetAuthorityError, TargetHttpControlAuthority,
    TargetRecord,
};

const RUNNERS: &str = "/api/v1/registered-targets";
// An environment definition can be 4 MiB before the server adds repository and revision metadata.
const MAX_MANAGEMENT_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

fn required_extension(request: &ManagementRequest) -> DiscoveryExtension {
    use ManagementRequest::*;
    match request {
        Environments(_) | Environment(_) | SaveEnvironment { .. } | RemoveEnvironment { .. } => {
            DiscoveryExtension {
                key: "environment_management",
                kind: "openengine.environment-management/v1",
                missing: "target does not advertise environment management",
            }
        }
        Runners | Register(_) | Rotate(_) | Revoke(_) | SetRunner { .. } | Resolve { .. } => {
            DiscoveryExtension {
                key: "runner_management",
                kind: "openengine.runner-management/v1",
                missing: "target does not advertise runner management",
            }
        }
    }
}

impl TargetHttpControlAuthority {
    pub(super) async fn manage_target(
        &self,
        target: &TargetRecord,
        request: ManagementRequest,
    ) -> Result<ManagementResponse, TargetAuthorityError> {
        self.require_human_credential()?;
        if matches!(target.access, TargetAccess::Direct) {
            return Err(authority_error("management requires a hosted target"));
        }
        let (origin, wire) = self
            .discovery_requiring(target, Some(required_extension(&request)))
            .await?;
        validate_controller_discovery(&wire, target.access.authentication())?;
        let auth = self.hosted_auth_descriptor(&origin, &wire)?;
        self.validate_hosted_metadata(&origin, &auth).await?;
        let access = self.access_token(target, &auth, &wire.audience).await?;
        let session = Management {
            authority: self,
            origin: &origin,
            access: &access,
        };
        let body = session
            .execute(request)
            .await
            .map_err(|e| e.redact_secret(&access))?;
        Ok(ManagementResponse {
            origin: origin.origin().ascii_serialization(),
            body,
        })
    }
}

struct Management<'a> {
    authority: &'a TargetHttpControlAuthority,
    origin: &'a Url,
    access: &'a AccessToken,
}

impl Management<'_> {
    async fn execute(&self, action: ManagementRequest) -> Result<Value, TargetAuthorityError> {
        use ManagementRequest::*;
        let client = &self.authority.client;
        let runners = |suffix: &str| same_origin_path(self.origin, &format!("{RUNNERS}{suffix}"));
        let request = match action {
            Runners => client.get(runners("")?),
            Register(body) => client.post(runners("")?).json(&body),
            Rotate(id) => client.post(runners(&format!("/{id}/rotate"))?),
            Revoke(id) => {
                let request = client.post(runners(&format!("/{id}/revoke"))?);
                return self.send(request, StatusCode::NO_CONTENT).await;
            }
            SetRunner { id, hours } => {
                let request = client
                    .post(runners(&format!("/{id}/settings"))?)
                    .json(&json!({"lostRunTimeoutHours":hours}));
                return self.send(request, StatusCode::NO_CONTENT).await;
            }
            Resolve { target, run } => {
                let request = client
                    .post(runners(&format!("/{target}/lost"))?)
                    .json(&json!({"runId":run.to_string(), "confirmed":true}));
                return self.send(request, StatusCode::NO_CONTENT).await;
            }
            Environments(scope) => self.read_environments(scope, "environments")?,
            Environment(env) => {
                self.read_environments(env.scope(), &format!("environments/{}", env.id()))?
            }
            SaveEnvironment { scope, body } => client
                .post(self.workspace_url(scope, "environments")?)
                .header("x-zeroshot-workspace", self.workspace_header(scope).await?)
                .json(&body),
            RemoveEnvironment {
                environment: env,
                revision,
            } => client
                .delete(self.workspace_url(env.scope(), &format!("environments/{}", env.id()))?)
                .header(
                    "x-zeroshot-workspace",
                    self.workspace_header(env.scope()).await?,
                )
                .json(&json!({"expectedRevision":revision.to_string()})),
        };
        self.send(request, StatusCode::OK).await
    }

    fn workspace_url(
        &self,
        scope: RunProfileScope,
        path: &str,
    ) -> Result<Url, TargetAuthorityError> {
        let scope = match scope {
            RunProfileScope::User => "user",
            RunProfileScope::Org => "org",
        };
        same_origin_path(
            self.origin,
            &format!("/native-v2/workspaces/{scope}/{path}"),
        )
    }

    fn read_environments(
        &self,
        scope: RunProfileScope,
        path: &str,
    ) -> Result<RequestBuilder, TargetAuthorityError> {
        Ok(self
            .authority
            .client
            .get(self.workspace_url(scope, path)?)
            .header("x-zeroshot-repository-format", "typed"))
    }

    async fn workspace_header(
        &self,
        scope: RunProfileScope,
    ) -> Result<HeaderValue, TargetAuthorityError> {
        let request = self
            .authority
            .client
            .get(self.workspace_url(scope, "bootstrap")?);
        let catalog = self.send(request, StatusCode::OK).await?;
        catalog["workspace"]["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .and_then(|id| HeaderValue::from_str(id).ok())
            .ok_or_else(|| authority_error("target workspace identity is invalid"))
    }

    async fn send(
        &self,
        request: RequestBuilder,
        expected: StatusCode,
    ) -> Result<Value, TargetAuthorityError> {
        let request = self
            .authority
            .authorized(request, self.access)?
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store");
        let operation = "target management";
        let (response, _) = self
            .authority
            .hosted_response((request, self.access), operation)
            .await?;
        if !response.status().is_success() {
            return Err(http_error(response, operation).await);
        }
        if response.status() != expected || response.headers().contains_key(CONTENT_RANGE) {
            return Err(authority_error("unexpected target management response"));
        }
        if expected == StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        read_json_with_limit(response, operation, MAX_MANAGEMENT_RESPONSE_BYTES).await
    }
}
