//! Only the authenticated reverse listener exposes this command. Its control-plane
//! caller owns the public run, selects the operation UUID and supplies fresh secrets.
use super::*;

impl Coordinator {
    async fn workflow(
        &self,
        run_id: RunId,
        part: RunId,
        command: Option<Command>,
    ) -> Result<RegisteredRecoveryReply, Error> {
        use RegisteredRecoveryReply as Response;
        let work = {
            let records = self.records.lock().await;
            let Some(r) = records.get(&run_id) else {
                return Ok(Response::Refused);
            };
            if r.current() != Some(&part) {
                return Ok(Response::Busy);
            }
            r.work.clone()
        };
        if let (Some(w), Some(command)) = (&work, command) {
            if w.id != part || w.phase != Phase::Running {
                return Ok(Response::Busy);
            }
            if !matches!(self.call(w, &command, 30).await?, Reply::Accepted) {
                return Ok(Response::Busy);
            }
        }
        // Expose only the coordinator's committed mirror. Publication and
        // evidence precede visibility, even across a lost worker reply.
        let mut reply = self
            .controller
            .registered_command(RegisteredRecovery::Workflow { run_id, part })
            .await?;
        if let Response::Workflow(state) = &mut reply {
            state.parked &= work.is_none();
        }
        Ok(reply)
    }

    async fn wake_workspace_gone(&self, run: &RunId, previous: &RunId) -> Result<bool, Error> {
        // A replay must return its original receipt even after successor cleanup.
        let idle_owner = |r: &Record| r.current() == Some(previous) && r.work.is_none();
        {
            let records = self.records.lock().await;
            let Some(r) = records.get(run).filter(|r| idle_owner(r)) else {
                return Ok(false);
            };
            if !r.can_resume() {
                return Ok(true);
            }
        }
        // Never hold the multi-run inventory lock across a Kubernetes API call.
        // launch() still rechecks ownership before opening the scheduling gate.
        if self
            .cluster
            .retained_claim(run.as_str())
            .await
            .map_err(Error::unavailable)?
        {
            return Ok(false);
        }
        Ok(self.records.lock().await.get(run).is_some_and(idle_owner))
    }

    async fn registered_resume(
        self: &Arc<Self>,
        (previous, successor): (RunId, RunId),
        params: RunResumeParams,
        (upstream_proxy, decisions): (Option<UpstreamProxy>, Option<Vec<RegisteredDecision>>),
    ) -> Result<RegisteredRecoveryReply, Error> {
        if upstream_proxy.is_some()
            && !self
                .policy
                .as_ref()
                .is_some_and(|p| p.offers(crate::native_v2_cli::OptionalCapability::UpstreamProxy))
        {
            return Ok(RegisteredRecoveryReply::Refused);
        }
        let wake = decisions.is_some();
        let root = params.run_id.clone();
        let result = self
            .resume(
                params,
                Some((previous.clone(), successor.clone(), decisions)),
                upstream_proxy,
            )
            .await;
        if wake
            && result
                .as_ref()
                .is_err_and(|e| e.kind() == TargetAuthorityErrorKind::Unavailable)
            && self.wake_workspace_gone(&root, &previous).await?
        {
            return Ok(RegisteredRecoveryReply::WorkspaceGone);
        }
        result?;
        Ok(RegisteredRecoveryReply::Accepted { successor })
    }

    pub(crate) async fn registered(
        self: &Arc<Self>,
        request: RegisteredRecovery,
    ) -> Result<RegisteredRecoveryReply, Error> {
        use RegisteredRecoveryReply as Reply;
        match request {
            RegisteredRecovery::Workflow { run_id, part } => {
                self.workflow(run_id, part, None).await
            }
            RegisteredRecovery::Stamp {
                run_id,
                part,
                entry,
                entered_at,
            } => {
                self.workflow(
                    run_id.clone(),
                    part.clone(),
                    Some(Command::Stamp {
                        run_id,
                        part,
                        entry,
                        entered_at,
                    }),
                )
                .await
            }
            RegisteredRecovery::Activate { run_id, part } => {
                self.workflow(
                    run_id.clone(),
                    part.clone(),
                    Some(Command::Activate { run_id, part }),
                )
                .await
            }
            RegisteredRecovery::Decide {
                run_id,
                part,
                decisions,
            } => {
                self.workflow(
                    run_id.clone(),
                    part.clone(),
                    Some(Command::Decide {
                        run_id,
                        part,
                        decisions,
                    }),
                )
                .await
            }
            RegisteredRecovery::Wake {
                previous,
                successor,
                params,
                upstream_proxy,
                decisions,
            } => {
                if self.wake_workspace_gone(&params.run_id, &previous).await? {
                    return Ok(Reply::WorkspaceGone);
                }
                self.registered_resume(
                    (previous, successor),
                    *params,
                    (upstream_proxy, Some(decisions)),
                )
                .await
            }
            RegisteredRecovery::Timeline { run_id } => {
                use crate::native_v2_observability::lineage::UnrecordedCut;
                let family = self
                    .controller
                    .run_lineage(&run_id)
                    .await
                    .map_err(|_| unavailable())?;
                if family.root() != &run_id {
                    return Ok(Reply::Refused);
                }
                let timeline = self
                    .controller
                    .observations()
                    .history_timeline(&family, UnrecordedCut::Refuse)
                    .await
                    .map_err(|_| unavailable())?;
                Ok(Reply::Timeline {
                    timeline: serde_json::to_value(timeline).map_err(|_| unavailable())?,
                })
            }
            RegisteredRecovery::Inspect { run_id } => {
                let records = self.records.lock().await;
                let Some(r) = records.get(&run_id) else {
                    return Ok(Reply::Refused);
                };
                let Some(current) = r.current().cloned() else {
                    return Ok(Reply::Busy);
                };
                Ok(Reply::State(RegisteredRecoveryState {
                    run_id,
                    current,
                    retained_until_ms: r.deadline,
                    recoverable: r.can_resume(),
                    pending: r
                        .work
                        .as_ref()
                        .filter(|w| Some(&w.id) != r.current())
                        .map(|w| w.id.clone()),
                }))
            }
            RegisteredRecovery::Resume {
                previous,
                successor,
                params,
                upstream_proxy,
            } => {
                if params.runtime.is_some()
                    || params.answer_vector_id.is_some()
                    || matches!(
                        params.from,
                        Some(RunResumeFrom::Answer { .. } | RunResumeFrom::Expiry { .. })
                    )
                {
                    return Ok(Reply::Refused);
                }
                self.registered_resume((previous, successor), *params, (upstream_proxy, None))
                    .await
            }
            RegisteredRecovery::Discard { run_id, previous } => {
                let receipt = self.discard(run_id, Some(previous)).await?;
                Ok(Reply::Discarded {
                    discarded: receipt.discarded,
                })
            }
        }
    }
}
