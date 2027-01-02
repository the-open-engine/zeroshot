//! A runner resumes a retained handoff with fresh credentials. Only the
//! controller's assignment survives the suspension, never the local proxy.
use super::*;
use openengine_cluster_protocol::{RunResumeParams, RunResumeResult, UpstreamProxy};

pub(super) async fn ensure_free(
    controller: &NativeV2PlatformController,
) -> Result<(), TargetAuthorityError> {
    if controller
        .list()
        .await
        .map_err(project_platform_error)?
        .iter()
        .any(|run| !run.phase.protocol_phase().is_terminal())
    {
        return Err(TargetAuthorityError::new(
            crate::native_v2_target_authority::TargetAuthorityErrorKind::Busy,
            "target busy",
        ));
    }
    Ok(())
}

impl ProductionTargetControllerFactory {
    pub(super) async fn resume_registered(
        &self,
        controller: &NativeV2PlatformController,
        mut params: RunResumeParams,
        mut scope: Option<UpstreamProxy>,
    ) -> Result<RunResumeResult, TargetAuthorityError> {
        let Some(contained) = self.registered_contained else {
            return Err(TargetAuthorityError::invalid(
                "expected a registered target",
            ));
        };
        let _admission = self.lock_workspace_admission().await;
        let assignment = params.run_id.clone();
        if let Some(position) = &mut params.if_revision {
            crate::native_v2_target_authority::registered::Assignment::load(
                controller,
                &assignment,
            )
            .await
            .and_then(|history| history.local(position))
            .map_err(|_| TargetAuthorityError::invalid("invalid handoff position"))?;
        }
        let (part, admitted) = controller
            .handoff_source(&assignment, params.if_revision.as_ref())
            .await
            .map_err(project_platform_error)?;
        ensure_free(controller).await?;
        self.runner_policy.validate_execution(
            &admitted.runtime,
            scope.is_some(),
            admitted
                .connection_requirements()
                .keys()
                .filter(|key| !params.connections.contains_key(*key)),
        )?;
        if !contained {
            crate::native_v2_local::validate_registered_logins(
                &admitted.runtime,
                &self.runner_policy,
            )?;
            if params.connection_resolver.is_none() {
                params.connections =
                    crate::native_v2_cli::local::connections::resolve_registered_resume(
                        &admitted,
                        params.connections,
                    )
                    .map_err(|e| TargetAuthorityError::invalid(e.to_string()))?;
            }
        }
        let successor = RunId::new(uuid::Uuid::now_v7().to_string());
        let mcp = remote_proxy::mcp::bind(&assignment, &admitted.runtime, scope.as_mut())
            .map_err(TargetAuthorityError::invalid)?;
        if let Some(scope) = scope
            && let Some(proxy) = remote_proxy::prepare(&successor, &assignment, scope, mcp)
                .await
                .map_err(|()| {
                    TargetAuthorityError::unavailable("upstream credential proxy unavailable")
                })?
        {
            proxy
                .activate(&successor)
                .map_err(|()| TargetAuthorityError::invalid("invalid proxy assignment"))?;
        }
        params.run_id = part.clone();
        params.part_id = part;
        params.successor_run_id = successor.clone();
        match controller.resume_public(params).await {
            Ok(mut receipt) => {
                receipt.run_id = assignment;
                Ok(receipt)
            }
            Err(error) => {
                remote_proxy::finish(&successor);
                Err(project_platform_error(error))
            }
        }
    }
}
