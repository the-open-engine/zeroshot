//! Serialize local recovery and reconcile immutable named answer receipts.
use super::*;

impl LocalCliBackend {
    pub(super) async fn admit_local_resume_runtime(
        &self,
        owner: &RunId,
        runtime: &openengine_cluster_protocol::RunResumeRuntime,
        github_token: bool,
    ) -> Result<RuntimePlan, NativeV2CliError> {
        let recovery = self.read_resume_recovery_document(owner)?;
        let environment = native_forge::capture_native_environment(&self.current_directory)?;
        admit_resume_runtime(&recovery, runtime, &environment, github_token).await
    }

    pub(in crate::native_v2_cli::local) async fn resume_local(
        &self,
        params: openengine_cluster_protocol::RunResumeParams,
        discard_workspace_changes: bool,
    ) -> Result<openengine_cluster_protocol::RunResumeResult, NativeV2CliError> {
        if let Some(runtime) = &params.runtime {
            // Public selection already verified the root and chose this private owner.
            self.admit_local_resume_runtime(&params.run_id, runtime, params.github_token.is_some())
                .await?;
        }
        if params.commit_identity.is_some() || params.commit_co_author.is_some() {
            return Err(local_message(
                "local runs keep the default delivery commit identity and credit no co-author",
            ));
        }
        // A concurrent addressed answer can follow an earlier answer's successor. Wait for
        // its claim outside the global submission lock so that launcher can publish the handoff.
        let addressed = params
            .from
            .as_ref()
            .and_then(RunResumeFrom::request_id)
            .is_some();
        let answer_claim = if addressed {
            Some(
                self.claim_recovery_workspace_within(&params.run_id, false, self.ready_timeout)
                    .await?,
            )
        } else {
            None
        };
        let (recovery, _claim) = {
            let _submission_lock = self.acquire_submission_lock().await?;
            self.reconcile_local_resume_claim(&params.run_id, self.ready_timeout)
                .await?;
            if let Some(
                from @ RunResumeFrom::Answer {
                    request_id: Some(id),
                    ..
                },
            ) = params.from.as_ref()
            {
                let family = self.lineage(&params.run_id).await?;
                let detail = crate::native_v2_observability::lineage::vectors::retained_request::<
                    NativeV2CliError,
                    _,
                >(
                    &family,
                    id,
                    crate::native_v2_runner::current_timestamp(),
                    |owner| self.history_ledger(owner),
                )
                .await?;
                if crate::native_v2_request::replay_answer_as(
                    &detail,
                    from,
                    params.answer_actor.as_ref(),
                )
                .map_err(local_message)?
                {
                    return Ok(openengine_cluster_protocol::RunResumeResult {
                        run_id: family.root().clone(),
                        current_part_id: family.current().clone(),
                        resumed_from: family.current().clone(),
                    });
                }
            }
            self.confirm_loss_for_resume(&params.run_id).await?;
            let status = self
                .status_local(RunStatusParams::new(params.run_id.clone()))
                .await?;
            if let Some(observed) = &params.if_revision {
                let family = self.lineage(&params.run_id).await?;
                let current = crate::native_v2_observability::lineage::run_position(
                    family.root(),
                    &params.run_id,
                    &status.at_cursor,
                );
                if observed != &current {
                    return Err(invalid_request(
                        "Run state changed; no recovery was submitted",
                    ));
                }
            }
            if let Some(successor) = &status.workspace_recovery.successor_run_id {
                return Err(if addressed {
                    crate::native_v2_cli::execution::stale_part(successor)
                } else {
                    invalid_request("Run state changed; refresh the run and retry the operation")
                });
            }
            let recoverable = can_continue(
                &status,
                &params,
                discard_workspace_changes,
                self.coordinator,
            )?;
            let rewinding = matches!(
                status.status,
                openengine_cluster_protocol::RunStatus::Suspended { .. }
            ) && matches!(
                params.from,
                Some(RunResumeFrom::Restart {} | RunResumeFrom::Checkpoint { .. })
            );
            let recovery = self
                .claimable_recovery_document(&status, recoverable, rewinding)
                .await?;
            let claim = match answer_claim {
                Some(claim) => claim,
                None => {
                    self.claim_recovery_workspace_within(
                        &params.run_id,
                        false,
                        RECOVERY_CLAIM_HANDOFF,
                    )
                    .await?
                }
            };
            if params.runtime.is_none() {
                self.retain_predecessor_delivery(&params.run_id, &recovery)
                    .await?;
            }
            (recovery, claim)
        };
        // Successor startup carries the prepared graph and checkpoint state; keep its large
        // future out of the native CLI's bounded resume stack.
        Box::pin(self.start_local_successor(params, recovery, discard_workspace_changes)).await
    }
}

fn can_continue(
    status: &RunStatusResult,
    params: &openengine_cluster_protocol::RunResumeParams,
    discard_workspace_changes: bool,
    coordinator: bool,
) -> Result<bool, NativeV2CliError> {
    if !coordinator
        && params.from.is_none()
        && matches!(
            &status.status,
            openengine_cluster_protocol::RunStatus::Suspended {
                suspension: openengine_cluster_protocol::RunSuspension::Handoff { .. },
                ..
            }
        )
    {
        return Err(invalid_request("this run is waiting for a handoff result"));
    }
    let mixed_wait = coordinator
        && matches!(
            &status.status,
            openengine_cluster_protocol::RunStatus::Suspended {
                suspension: openengine_cluster_protocol::RunSuspension::Wait { .. },
                ..
            }
        );
    if !mixed_wait {
        reject_suspended_selection(
            &status.status,
            params.from.as_ref(),
            discard_workspace_changes,
        )?;
    }
    Ok(mixed_wait
        || status.workspace_recovery.recoverable
        || file_inputs::request_can_resume(&status.status, params.from.as_ref()))
}

pub(super) fn reject_suspended_selection(
    status: &openengine_cluster_protocol::RunStatus,
    from: Option<&RunResumeFrom>,
    discard: bool,
) -> Result<(), NativeV2CliError> {
    if !matches!(
        status,
        openengine_cluster_protocol::RunStatus::Suspended { .. }
    ) && matches!(
        from,
        Some(RunResumeFrom::Answer { .. } | RunResumeFrom::Expiry { .. })
    ) {
        return Err(invalid_request("answer requires a suspended run"));
    }
    if let openengine_cluster_protocol::RunStatus::Suspended { suspension, .. } = status {
        if matches!(
            from,
            Some(RunResumeFrom::Restart {} | RunResumeFrom::Checkpoint { .. })
        ) {
            return Ok(());
        }
        if from.and_then(RunResumeFrom::request_id).is_some() && !discard {
            return Ok(());
        }
        if matches!(
            suspension,
            openengine_cluster_protocol::RunSuspension::Request { .. }
        ) {
            crate::native_v2_request::resolve(
                suspension,
                from,
                crate::native_v2_runner::current_timestamp(),
            )
            .map_err(invalid_request)?;
            if discard {
                return Err(invalid_request("answer cannot discard workspace changes"));
            }
            return Ok(());
        }
        if matches!(
            from,
            Some(RunResumeFrom::Answer { .. } | RunResumeFrom::Expiry { .. })
        ) {
            return Err(invalid_request("answer requires a request suspension"));
        }
        if from.is_some() || discard {
            return Err(local_message(
                "a suspended run continues with plain resume or rewinds with --restart or --from-checkpoint; --discard-workspace-changes needs a rewind",
            ));
        }
        if let Some(due) = suspension.due_at()
            && crate::native_v2_runner::current_timestamp() < due
        {
            return Err(local_message(format!("wait is due at {}", due.get())));
        }
    }
    Ok(())
}
