const MAX_PROFILE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
use openengine_cluster_protocol::{
    RunProfile, RunProfileDefaultRequest, RunProfileDefaultResult, RunProfileDeleteResult,
    RunProfileListRequest, RunProfileListResult, RunProfileMutationResult, RunProfileRunRequest,
    GraphSpec, RunProfileSelector, RunProfileSetRequest, RunSubmitResult, RuntimePlan,
};
use reqwest::header::{ACCEPT, CACHE_CONTROL};

use super::contract::{RunProfilesDescriptor, authority_error};
use super::{
    TargetHttpControlAuthority, RequestCapabilities, graph_has_worker,
    require_request_capabilities, require_git_transport,
};
use super::access::AccessToken;
use crate::native_v2_target::{TargetAccess, TargetAuthorityError, TargetRecord};

enum ProfileOperation {
    List,
    Show,
    Set,
    Delete,
    Default,
    Run,
}

impl ProfileOperation {
    fn route<'a>(&self, routes: &'a RunProfilesDescriptor) -> &'a reqwest::Url {
        match self {
            Self::List => &routes.list,
            Self::Show => &routes.show,
            Self::Set => &routes.set,
            Self::Delete => &routes.delete,
            Self::Default => &routes.default,
            Self::Run => &routes.run,
        }
    }

    const fn label(&self) -> &'static str {
        match self {
            Self::List => "profile list",
            Self::Show => "profile show",
            Self::Set => "profile set",
            Self::Delete => "profile delete",
            Self::Default => "profile default",
            Self::Run => "profile run",
        }
    }
}

trait ProfileBody: serde::Serialize + Sync {
    fn requests_invoker(&self) -> bool {
        false
    }
    fn requires_workspaces(&self) -> bool {
        false
    }

    fn stored_plan(&self) -> Option<(&GraphSpec, &RuntimePlan)> {
        None
    }

    fn requires_git_transport(&self) -> bool {
        false
    }

    fn requires_comparison(&self) -> bool {
        false
    }

    fn issue_references(&self) -> bool {
        false
    }
}

impl ProfileBody for RunProfileListRequest {}
impl ProfileBody for RunProfileSelector {}
impl ProfileBody for RunProfileDefaultRequest {}
impl ProfileBody for RunProfileRunRequest {
    fn requests_invoker(&self) -> bool {
        self.requests.is_some()
    }
    fn requires_comparison(&self) -> bool {
        self.source
            .iter()
            .chain(&self.context_sources)
            .any(|s| s.comparison.is_some())
    }
    fn requires_workspaces(&self) -> bool {
        self.workspace.is_some()
    }
    fn issue_references(&self) -> bool {
        zeroshot_engine::native_v2_admission::input_names_issue_url(&self.initial_input)
    }
    fn requires_git_transport(&self) -> bool {
        self.source
            .as_ref()
            .is_some_and(openengine_cluster_protocol::ResolvedSource::requires_git_transport)
            || self
                .context_sources
                .iter()
                .any(openengine_cluster_protocol::ResolvedSource::requires_git_transport)
            || self.git_credentials.is_some()
    }
}

impl ProfileBody for RunProfileSetRequest {
    fn stored_plan(&self) -> Option<(&GraphSpec, &RuntimePlan)> {
        Some((&self.graph, &self.runtime))
    }
}

impl TargetHttpControlAuthority {
    async fn profile_access(
        &self,
        target: &TargetRecord,
        input: &impl ProfileBody,
    ) -> Result<(RunProfilesDescriptor, Option<AccessToken>, bool), TargetAuthorityError> {
        let (origin, wire) = self.discovery(target).await?;
        if input.requests_invoker() && matches!(target.access, TargetAccess::Direct) {
            return Err(authority_error(
                "--requests requires an ordinary hosted launch",
            ));
        }
        let controller = super::contract::build_controller_descriptor(
            &origin,
            wire.clone(),
            target.access.authentication(),
        )?;
        let routes = controller.run_profiles.clone().ok_or_else(|| {
            authority_error("target does not advertise zeroshot.run-profiles/v1 profile management")
        })?;
        let auth = match target.access {
            TargetAccess::Direct => {
                self.require_no_machine_for_direct()?;
                None
            }
            TargetAccess::Hosted { .. } => {
                let auth = self.hosted_auth_descriptor(&origin, &wire)?;
                self.validate_hosted_metadata(&origin, &auth).await?;
                Some(auth)
            }
        };
        if let Some((graph, runtime)) = input.stored_plan() {
            require_request_capabilities(
                &controller,
                RequestCapabilities {
                    request_ask: graph_has_worker(
                        &graph.root,
                        zeroshot_engine::native_v2_request::ASK_WORKER_REF,
                    ),
                    request_inbox: graph_has_worker(
                        &graph.root,
                        zeroshot_engine::native_v2_request::inbox::INBOX_WORKER_REF,
                    ),
                    run_launches: !crate::native_v2_request::launch::nodes(&graph.root).is_empty(),
                    request_wait: graph_has_worker(
                        &graph.root,
                        zeroshot_engine::native_v2_wait::WAIT_WORKER_REF,
                    ),
                    ..RequestCapabilities::default()
                },
            )?;
            super::require_profile_capabilities(&controller, runtime)?;
        }
        require_request_capabilities(
            &controller,
            RequestCapabilities {
                request_inbox: input.requests_invoker(),
                run_workspaces: input.requires_workspaces(),
                resource_resolution: input.requires_comparison(),
                issue_references: input.issue_references(),
                ..RequestCapabilities::default()
            },
        )?;
        require_git_transport(&controller, input.requires_git_transport())?;
        let access = match auth {
            Some(auth) => Some(
                self.access_token(target, &auth, &controller.audience)
                    .await?,
            ),
            None => None,
        };
        Ok((routes, access, controller.run_launch_names))
    }

    async fn profile_json<I, O>(
        &self,
        target: &TargetRecord,
        operation: ProfileOperation,
        input: &I,
    ) -> Result<O, TargetAuthorityError>
    where
        I: ProfileBody,
        O: serde::de::DeserializeOwned,
    {
        let (routes, access, launch_names) = self.profile_access(target, input).await?;
        let mut body = serde_json::to_value(input)
            .map_err(|_| authority_error("profile request is malformed"))?;
        if matches!(operation, ProfileOperation::Run)
            && let Some(environment) = &self.environment_ref
        {
            body["environmentRef"] = serde_json::to_value(environment)
                .map_err(|_| authority_error("invalid saved environment"))?;
        }
        if !launch_names && let Some(body) = body.as_object_mut() {
            body.remove("profileName");
            body.remove("environmentName");
        }
        let url = operation.route(&routes).clone();
        let builder = self
            .with_access(self.client.post(url.clone()), access.as_deref())?
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store")
            .json(&body);
        let result = async {
            let response = builder
                .send()
                .await
                .map_err(|error| TargetAuthorityError::request_failed(operation.label(), &error))?;
            self.invalidate_rejected_access(&response, access.as_ref())
                .await;
            super::contract::read_success_json_with_limit(
                response,
                &url,
                operation.label(),
                if matches!(operation, ProfileOperation::Set | ProfileOperation::Show) {
                    MAX_PROFILE_RESPONSE_BYTES
                } else {
                    super::contract::MAX_RESPONSE_BYTES
                },
            )
            .await
        }
        .await;
        match operation {
            ProfileOperation::Run => result.map_err(TargetAuthorityError::submission),
            _ => result,
        }
    }

    pub(super) async fn profile_list(
        &self,
        target: &TargetRecord,
        request: RunProfileListRequest,
    ) -> Result<RunProfileListResult, TargetAuthorityError> {
        self.profile_json(target, ProfileOperation::List, &request)
            .await
    }

    pub(super) async fn profile_show(
        &self,
        target: &TargetRecord,
        selector: RunProfileSelector,
    ) -> Result<RunProfile, TargetAuthorityError> {
        self.profile_json(target, ProfileOperation::Show, &selector)
            .await
    }

    pub(super) async fn profile_set(
        &self,
        target: &TargetRecord,
        request: RunProfileSetRequest,
    ) -> Result<RunProfileMutationResult, TargetAuthorityError> {
        self.profile_json(target, ProfileOperation::Set, &request)
            .await
    }

    pub(super) async fn profile_delete(
        &self,
        target: &TargetRecord,
        selector: RunProfileSelector,
    ) -> Result<RunProfileDeleteResult, TargetAuthorityError> {
        self.profile_json(target, ProfileOperation::Delete, &selector)
            .await
    }

    pub(super) async fn profile_default(
        &self,
        target: &TargetRecord,
        request: RunProfileDefaultRequest,
    ) -> Result<RunProfileDefaultResult, TargetAuthorityError> {
        self.profile_json(target, ProfileOperation::Default, &request)
            .await
    }

    pub(super) async fn profile_run(
        &self,
        target: &TargetRecord,
        request: &RunProfileRunRequest,
    ) -> Result<RunSubmitResult, TargetAuthorityError> {
        self.profile_json(target, ProfileOperation::Run, request)
            .await
    }
}

#[cfg(test)]
#[path = "profiles/tests.rs"]
mod tests;
