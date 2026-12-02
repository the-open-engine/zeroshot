use openengine_cluster_protocol::{
    RunCheckpointsParams, RunCheckpointsResult, RunDiscardWorkspaceParams,
    RunDiscardWorkspaceResult, RunResumeParams, RunResumeResult,
};

use super::{TargetAuthorityError, TargetHttpControlAuthority, TargetRecord};

impl TargetHttpControlAuthority {
    pub(in super::super) async fn hosted_recovery_version(
        &self,
        target: &TargetRecord,
    ) -> Result<Option<openengine_cluster_protocol::HostedRecoveryVersion>, TargetAuthorityError>
    {
        let (auth, _) = self.descriptors(target).await?;
        auth.hosted_runs.recovery_version.map(Some).ok_or_else(|| {
            TargetAuthorityError::new(
                "target does not advertise a supported hosted workspace recovery kind",
            )
        })
    }

    pub(in super::super) async fn hosted_resume_v2(
        &self,
        target: &TargetRecord,
        params: openengine_cluster_protocol::HostedRunResumeParams,
    ) -> Result<openengine_cluster_protocol::HostedRunResumeResult, TargetAuthorityError> {
        params.validate().map_err(TargetAuthorityError::new)?;
        if params
            .from
            .as_ref()
            .and_then(openengine_cluster_protocol::RunResumeFrom::request_id)
            .is_some()
        {
            crate::native_v2_target::TargetControlAuthority::validate_request_ask(self, target)
                .await?;
        }
        let (routes, access) = self
            .require_hosted_run_access_for(target, params.git_credentials.is_some())
            .await?;
        if routes.recovery_version != Some(openengine_cluster_protocol::HostedRecoveryVersion::V2) {
            return Err(TargetAuthorityError::new(
                "target does not advertise hosted recovery v2",
            ));
        }
        let run_id = params.run_id.clone();
        let receipt: Box<serde_json::value::RawValue> = self
            .hosted_run_post(
                (routes.resume_url(&run_id)?, &access, params),
                "hosted v2 resume",
                None,
            )
            .await?;
        let result: openengine_cluster_protocol::HostedRunResumeResult =
            decode_recovery_receipt(&receipt)?;
        if result.run_id != run_id {
            return Err(TargetAuthorityError::new(
                "hosted v2 resume returned a different logical run",
            ));
        }
        Ok(result)
    }

    pub(in super::super) async fn hosted_checkpoints_v2(
        &self,
        target: &TargetRecord,
        params: RunCheckpointsParams,
    ) -> Result<openengine_cluster_protocol::HostedRunCheckpointsResult, TargetAuthorityError> {
        params
            .validate()
            .map_err(|error| TargetAuthorityError::new(error.to_string()))?;
        let (routes, access) = self.require_hosted_run_access(target).await?;
        if routes.recovery_version != Some(openengine_cluster_protocol::HostedRecoveryVersion::V2) {
            return Err(TargetAuthorityError::new(
                "target does not advertise hosted recovery v2",
            ));
        }
        let run_id = params.run_id.clone();
        let receipt: Box<serde_json::value::RawValue> = self
            .hosted_run_post(
                (routes.checkpoints_url(&run_id)?, &access, params),
                "hosted v2 checkpoints",
                None,
            )
            .await?;
        let result: openengine_cluster_protocol::HostedRunCheckpointsResult =
            decode_recovery_receipt(&receipt)?;
        result.validate().map_err(TargetAuthorityError::new)?;
        if result.run_id != run_id {
            return Err(TargetAuthorityError::new(
                "hosted v2 checkpoints returned a different logical run",
            ));
        }
        Ok(result)
    }
    pub(in super::super) async fn hosted_run_vector(
        &self,
        target: &TargetRecord,
        params: openengine_cluster_protocol::RunVectorParams,
    ) -> Result<Option<openengine_cluster_protocol::RunVectorResult>, TargetAuthorityError> {
        let (auth, controller) = self
            .descriptors_inner(target, super::super::TargetSessionPurpose::RunVectors)
            .await?;
        let Some(url) = auth.hosted_runs.vector_url(&params.run_id)? else {
            return Ok(None);
        };
        let access = self
            .access_token(target, &auth, &controller.audience)
            .await?;
        self.hosted_run_post(
            (url, &access, params),
            "hosted run vector",
            Some(openengine_cluster_protocol::MAX_VECTOR_RESPONSE_BYTES),
        )
        .await
        .map(Some)
    }

    pub(in super::super) async fn hosted_inbox_show(
        &self,
        target: &TargetRecord,
        params: openengine_cluster_protocol::InboxShowParams,
    ) -> Result<Option<openengine_cluster_protocol::InboxShowResult>, TargetAuthorityError> {
        let (auth, controller) = self
            .descriptors_inner(target, super::super::TargetSessionPurpose::RequestAsk)
            .await?;
        if params.request_id.is_some() && !controller.request_ids {
            return Err(TargetAuthorityError::new(
                "target does not support selecting an inbox request ID",
            ));
        }
        let url = auth.hosted_runs.inbox_show_url(&params.run_id)?;
        let access = self
            .access_token(target, &auth, &controller.audience)
            .await?;
        self.hosted_run_post(
            (url, &access, params),
            "hosted inbox show",
            Some(openengine_cluster_protocol::MAX_REQUEST_RESPONSE_BYTES),
        )
        .await
        .map(Some)
    }

    pub(in super::super) async fn hosted_run_vectors(
        &self,
        target: &TargetRecord,
        params: openengine_cluster_protocol::RunVectorsParams,
    ) -> Result<Option<openengine_cluster_protocol::RunVectorsResult>, TargetAuthorityError> {
        let (auth, controller) = self
            .descriptors_inner(target, super::super::TargetSessionPurpose::RunVectors)
            .await?;
        let Some(url) = auth.hosted_runs.vectors_url(&params.run_id)? else {
            return Ok(None);
        };
        let access = self
            .access_token(target, &auth, &controller.audience)
            .await?;
        self.hosted_run_post((url, &access, params), "hosted run vectors", None)
            .await
            .map(Some)
    }

    pub(in super::super) async fn hosted_inbox_list(
        &self,
        target: &TargetRecord,
        params: openengine_cluster_protocol::InboxListParams,
    ) -> Result<Option<openengine_cluster_protocol::InboxListResult>, TargetAuthorityError> {
        let (auth, controller) = self
            .descriptors_inner(target, super::super::TargetSessionPurpose::RequestAsk)
            .await?;
        let mut params = params;
        if !controller.request_ids && params.include_request_ids {
            if params
                .after
                .as_ref()
                .is_some_and(|after| after.as_str().contains('/'))
            {
                return Err(TargetAuthorityError::new(
                    "target does not support per-request inbox cursors",
                ));
            }
            params.include_request_ids = false;
        }
        let url = auth.hosted_runs.inbox_list_url()?;
        let access = self
            .access_token(target, &auth, &controller.audience)
            .await?;
        self.hosted_run_post((url, &access, params), "hosted inbox list", None)
            .await
            .map(Some)
    }

    pub(in super::super) async fn hosted_run_suspend(
        &self,
        target: &TargetRecord,
        params: openengine_cluster_protocol::RunSuspendParams,
    ) -> Result<Option<zeroshot_engine::native_v2_cli::CliRunStatusResult>, TargetAuthorityError>
    {
        let (auth, controller) = self
            .descriptors_inner(target, super::super::TargetSessionPurpose::RunSuspension)
            .await?;
        let Some(url) = auth.hosted_runs.suspend_url(&params.run_id)? else {
            return Ok(None);
        };
        let access = self
            .access_token(target, &auth, &controller.audience)
            .await?;
        self.hosted_run_post((url, &access, params), "hosted run suspend", None)
            .await
            .map(Some)
    }

    pub(in super::super) async fn hosted_run_resume(
        &self,
        target: &TargetRecord,
        params: RunResumeParams,
    ) -> Result<RunResumeResult, TargetAuthorityError> {
        if let Some(runtime) = &params.runtime {
            crate::native_v2_target::TargetControlAuthority::validate_resume_runtime(
                self, target, runtime,
            )
            .await?;
        }
        if matches!(
            params.from,
            Some(
                openengine_cluster_protocol::RunResumeFrom::Answer { .. }
                    | openengine_cluster_protocol::RunResumeFrom::Expiry { .. }
            )
        ) {
            crate::native_v2_target::TargetControlAuthority::validate_request_ask(self, target)
                .await?;
        }
        let (routes, access) = self
            .require_hosted_run_access_for(target, params.git_credentials.is_some())
            .await?;
        let url = routes.resume_url(&params.run_id)?;
        if routes.recovery_version != Some(openengine_cluster_protocol::HostedRecoveryVersion::V1) {
            return Err(TargetAuthorityError::new(
                "legacy recovery requires hosted workspace recovery v1",
            ));
        }
        self.hosted_run_post((url, &access, params), "hosted workspace resume", None)
            .await
    }

    pub(in super::super) async fn hosted_run_checkpoints(
        &self,
        target: &TargetRecord,
        params: RunCheckpointsParams,
    ) -> Result<RunCheckpointsResult, TargetAuthorityError> {
        let (routes, access) = self.require_hosted_run_access(target).await?;
        let url = routes.checkpoints_url(&params.run_id)?;
        if routes.recovery_version != Some(openengine_cluster_protocol::HostedRecoveryVersion::V1) {
            return Err(TargetAuthorityError::new(
                "legacy checkpoints require hosted workspace recovery v1",
            ));
        }
        self.hosted_run_post((url, &access, params), "hosted workspace checkpoints", None)
            .await
    }

    pub(in super::super) async fn hosted_run_discard_workspace(
        &self,
        target: &TargetRecord,
        params: RunDiscardWorkspaceParams,
    ) -> Result<RunDiscardWorkspaceResult, TargetAuthorityError> {
        let (routes, access) = self.require_hosted_run_access(target).await?;
        let url = routes.discard_workspace_url(&params.run_id)?;
        self.hosted_run_post(
            (url, &access, params),
            "hosted workspace discard_workspace",
            None,
        )
        .await
    }
}

// Serde structs accept positional arrays too. Check the envelope without collapsing duplicate
// fields into a Value/Map before typed decoding, and retain the existing bounded JSON validation.
fn decode_recovery_receipt<T: serde::de::DeserializeOwned>(
    receipt: &serde_json::value::RawValue,
) -> Result<T, TargetAuthorityError> {
    let malformed = || TargetAuthorityError::new("hosted v2 recovery returned a malformed receipt");
    if !receipt.get().starts_with('{') {
        return Err(malformed());
    }
    openengine_cluster_protocol::bounded_json_from_str(receipt.get()).map_err(|_| malformed())
}
