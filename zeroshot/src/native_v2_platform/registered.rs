//! Private controls on a registered target. Public resume and answer APIs cannot
//! assign gateway decisions, skip wait policy or activate an execution.
use super::*;
use crate::{
    native_v2_hosting::{project_platform_error, remote_proxy},
    native_v2_target_authority::TargetAuthorityError as Error,
    v2_run_ledger::{RunPhase, RunSnapshot},
};
use openengine_cluster_protocol::{
    RegisteredDecision, RegisteredRecovery as Command, RegisteredRecoveryReply as Reply,
    RegisteredRecoveryState, RegisteredWorkflowState, UpstreamProxy,
};

mod decisions;

#[derive(Default)]
pub(crate) struct ActivationGates {
    pending: std::sync::Mutex<BTreeMap<RunId, Gate>>,
}

struct Gate {
    activated: watch::Sender<bool>,
    decisions: Option<Vec<RegisteredDecision>>,
}

pub(super) struct Staged {
    pub activated: watch::Receiver<bool>,
    pub decisions: Option<Vec<RegisteredDecision>>,
}

impl ActivationGates {
    pub(crate) fn stage(
        &self,
        id: &RunId,
        decisions: Option<Vec<RegisteredDecision>>,
    ) -> Result<(), Error> {
        let mut pending = self.pending.lock().expect("activation gates");
        if let Some(existing) = pending.get(id) {
            return if existing.decisions == decisions {
                Ok(())
            } else {
                Err(Error::conflict("different pending operation"))
            };
        }
        pending.insert(
            id.clone(),
            Gate {
                activated: watch::channel(false).0,
                decisions,
            },
        );
        Ok(())
    }

    pub(super) fn get(&self, id: &RunId) -> Option<Staged> {
        self.pending
            .lock()
            .expect("activation gates")
            .get(id)
            .map(|gate| Staged {
                activated: gate.activated.subscribe(),
                decisions: gate.decisions.clone(),
            })
    }

    pub(super) fn is_wake(&self, id: &RunId) -> bool {
        self.pending
            .lock()
            .expect("activation gates")
            .get(id)
            .is_some_and(|gate| gate.decisions.is_some())
    }

    fn activate(&self, id: &RunId) {
        if let Some(gate) = self.pending.lock().expect("activation gates").get(id) {
            gate.activated.send_replace(true);
        }
    }

    pub(crate) fn remove(&self, id: &RunId) {
        self.pending.lock().expect("activation gates").remove(id);
    }
}

impl NativeV2PlatformController {
    pub(crate) async fn registered_command(&self, command: Command) -> Result<Reply, Error> {
        match command {
            Command::Stamp {
                run_id,
                part,
                entry,
                entered_at,
            } => {
                self.stamp_registered_entry((run_id, part), entry, entered_at)
                    .await
            }
            Command::Workflow { run_id, part } => {
                self.registered_workflow(run_id, part, None).await
            }
            Command::Activate { run_id, part } => {
                self.registered_workflow(run_id, part, Some(Vec::new()))
                    .await
            }
            Command::Decide {
                run_id,
                part,
                decisions,
            } if !decisions.is_empty() => {
                self.registered_workflow(run_id, part, Some(decisions))
                    .await
            }
            Command::Wake {
                previous,
                successor,
                params,
                upstream_proxy,
                decisions,
            } => {
                self.registered_wake((previous, successor), *params, (upstream_proxy, decisions))
                    .await
            }
            Command::Inspect { run_id } => {
                let family = self
                    .run_lineage(&run_id)
                    .await
                    .map_err(project_platform_error)?;
                if family.root() != &run_id
                    || self
                        .ledger
                        .get(family.current())
                        .await
                        .map_err(ledger_error)?
                        .is_none()
                {
                    return Ok(Reply::Refused);
                }
                let current = family.current().clone();
                // Native registrations can wake a parked workspace but do
                // not implement failed-run Resume. Kubernetes reports that
                // separate capability through its coordinator's Inspect.
                Ok(Reply::State(RegisteredRecoveryState {
                    run_id,
                    current,
                    recoverable: false,
                    retained_until_ms: None,
                    pending: None,
                }))
            }
            Command::Timeline { run_id } => {
                use crate::native_v2_observability::lineage::UnrecordedCut;
                let family = self
                    .run_lineage(&run_id)
                    .await
                    .map_err(project_platform_error)?;
                if family.root() != &run_id {
                    return Ok(Reply::Refused);
                }
                let timeline = self
                    .observations()
                    .history_timeline(&family, UnrecordedCut::Refuse)
                    .await
                    .map_err(|_| Error::unavailable("timeline unavailable"))?;
                Ok(Reply::Timeline {
                    timeline: serde_json::to_value(timeline)
                        .map_err(|_| Error::unavailable("timeline unavailable"))?,
                })
            }
            Command::Discard { run_id, previous } => {
                let family = self
                    .run_lineage(&run_id)
                    .await
                    .map_err(project_platform_error)?;
                if family.root() != &run_id || family.current() != &previous {
                    return Ok(Reply::Refused);
                }
                let receipt = self
                    .discard_workspace(RunDiscardWorkspaceParams::new(previous))
                    .await
                    .map_err(project_platform_error)?;
                Ok(Reply::Discarded {
                    discarded: receipt.discarded,
                })
            }
            _ => Ok(Reply::Refused),
        }
    }

    async fn current_registered_part(&self, root: &RunId, part: &RunId) -> Result<bool, Error> {
        let lineage = self
            .run_lineage(root)
            .await
            .map_err(project_platform_error)?;
        Ok(lineage.root() == root && lineage.current() == part)
    }

    async fn stamp_registered_entry(
        &self,
        (run_id, part): (RunId, RunId),
        entry: String,
        entered_at: openengine_cluster_protocol::UnixTimestampMillis,
    ) -> Result<Reply, Error> {
        let _control = self.lock_run_control(&part).await;
        if !self.current_registered_part(&run_id, &part).await? {
            return Ok(Reply::Refused);
        }
        let Some(stored) = self.ledger.get(&part).await.map_err(ledger_error)? else {
            return Ok(Reply::Busy);
        };
        if stored.snapshot.phase == RunPhase::Running
            && let Some((pending, stamp)) = &stored.snapshot.registered_entry
            && pending == &entry
        {
            match stamp {
                Some(stamp) if stamp != &entered_at => return Ok(Reply::Refused),
                None => {
                    self.ledger
                        .append(
                            &part,
                            vec![RunEvent::RegisteredEntry {
                                entry,
                                entered_at: Some(entered_at),
                            }],
                        )
                        .await
                        .map_err(ledger_error)?;
                }
                _ => {}
            }
        }
        self.registered_workflow(run_id, part, None).await
    }

    #[cfg(feature = "kubernetes")]
    pub(crate) async fn retained_registered_workspace(&self, id: &RunId) -> bool {
        // Public recovery is intentionally false while an answer or a timer is
        // pending. The worker reports actual storage ownership to its coordinator.
        self.allocator.committed_recovery(id).await.recoverable
    }

    fn prepare_wake_access(
        &self,
        admitted: &AdmittedRun,
        params: &mut RunResumeParams,
        proxy: bool,
    ) -> Result<(), Error> {
        let Some(policy) = &self.target_policy else {
            return Ok(());
        };
        policy.validate_runtime(&admitted.runtime, proxy)?;
        if !self.native_registration {
            return Ok(());
        }
        crate::native_v2_local::validate_registered_logins(&admitted.runtime, policy)?;
        if params.connection_resolver.is_some() {
            return Ok(());
        }
        let mut missing = admitted.connection_requirements();
        missing.retain(|key, _| !params.connections.contains_key(key));
        if missing.is_empty() {
            return Ok(());
        }
        if missing.keys().any(|key| !policy.connection(key.as_str())) {
            return Err(Error::invalid("local connection disabled by runner"));
        }
        let root = crate::native_v2_cli::default_local_state_root()
            .map_err(|_| Error::unavailable("runner connections unavailable"))?;
        params.connections.extend(
            crate::native_v2_cli::local::connections::read_selected(&root, missing)
                .map_err(|_| Error::invalid("required runner connection unavailable"))?,
        );
        Ok(())
    }

    async fn registered_wake(
        &self,
        (previous, successor): (RunId, RunId),
        mut params: RunResumeParams,
        (mut proxy, decisions): (Option<UpstreamProxy>, Vec<RegisteredDecision>),
    ) -> Result<Reply, Error> {
        if invalid_wake(&params, &previous, &successor) {
            return Ok(Reply::Refused);
        }
        // Replays resolve under the same turn as submissions. A busy wake must leave
        // the retained workspace, outstanding answers and any sibling proxy untouched.
        let _turn = self.submission_turn.lock().await;
        let family = self
            .run_lineage(&params.run_id)
            .await
            .map_err(project_platform_error)?;
        if family.root() != &params.run_id {
            return Ok(Reply::Refused);
        }
        if family
            .parts()
            .windows(2)
            .any(|pair| pair[0] == previous && pair[1] == successor)
        {
            return Ok(Reply::Accepted { successor });
        }
        if family.current() != &previous {
            return Ok(Reply::Refused);
        }
        let Some(source) = self.ledger.get(&previous).await.map_err(ledger_error)? else {
            return Ok(Reply::Refused);
        };
        if source.snapshot.phase != RunPhase::Suspended
            || params.if_revision.as_ref() != Some(&source.snapshot.cursor)
        {
            return Ok(Reply::Refused);
        }
        self.wait_runtime_settled(&previous).await;
        if !self
            .allocator
            .workspace_recovery(&previous)
            .await
            .recoverable
        {
            return Ok(Reply::WorkspaceGone);
        }
        // Only Platform's DB clock decides when a registered timer is due.
        if decisions.is_empty() && !has_timer(&source.snapshot) {
            return Ok(Reply::Busy);
        }
        self.require_unused_run_id(&successor)
            .await
            .map_err(project_platform_error)?;
        match self.require_capacity().await {
            Err(NativeV2PlatformError::Busy) => return Ok(Reply::Busy),
            result => result.map_err(project_platform_error)?,
        }
        self.prepare_wake_access(&source.admitted, &mut params, proxy.is_some())?;
        let mcp = remote_proxy::mcp::bind(&successor, &source.admitted.runtime, proxy.as_mut())
            .map_err(Error::invalid)?;
        params.if_revision = Some(crate::native_v2_observability::lineage::run_position(
            &params.run_id,
            &previous,
            &source.snapshot.cursor,
        ));
        params.run_id = previous.clone();
        params.part_id = previous;
        params.successor_run_id = successor.clone();
        if let Some(scope) = proxy
            && let Some(proxy) = remote_proxy::prepare(&successor, scope, mcp)
                .await
                .map_err(|_| Error::unavailable("proxy unavailable"))?
        {
            proxy
                .activate(&successor)
                .map_err(|_| Error::invalid("proxy binding rejected"))?;
        }
        self.registered.stage(&successor, Some(decisions))?;
        if let Err(error) = self.resume_in_turn(&params, true).await {
            if self
                .ledger
                .get(&successor)
                .await
                .map_err(ledger_error)?
                .is_none()
            {
                self.registered.remove(&successor);
                remote_proxy::finish(&successor);
            }
            return Err(project_platform_error(error));
        }
        Ok(Reply::Accepted { successor })
    }

    async fn registered_workflow(
        &self,
        run_id: RunId,
        part: RunId,
        action: Option<Vec<RegisteredDecision>>,
    ) -> Result<Reply, Error> {
        if !self.current_registered_part(&run_id, &part).await? {
            return Ok(Reply::Refused);
        }
        let Some(mut stored) = self.ledger.get(&part).await.map_err(ledger_error)? else {
            return Ok(Reply::Busy);
        };
        if let Some(decisions) = action {
            if decisions.is_empty() {
                self.registered.activate(&part);
            } else {
                let runtime = self.runtimes.lock().await.get(&part).cloned();
                if let Some(RuntimeSlot::Running(engine)) = runtime {
                    let _turn = engine.branch_answer_turn().await;
                    stored = self
                        .ledger
                        .get(&part)
                        .await
                        .map_err(ledger_error)?
                        .ok_or_else(|| Error::unavailable("ledger unavailable"))?;
                    if stored.snapshot.phase == RunPhase::Running {
                        self.apply_registered_decisions(&mut stored, decisions, Some(&engine))
                            .await
                            .map_err(decision_error)?;
                        engine.notify_branch_changed();
                    }
                }
            }
        }
        let parked = stored.snapshot.phase == RunPhase::Suspended;
        if parked {
            self.wait_runtime_settled(&part).await;
        }
        Ok(Reply::Workflow(workflow_state(
            run_id,
            &stored.snapshot,
            parked,
        )?))
    }
}

pub(super) fn has_timer(snapshot: &RunSnapshot) -> bool {
    // The host checks every hold when deciding when to wake. The public
    // representative alone need not describe the entire restored frontier.
    snapshot
        .suspension
        .iter()
        .chain(
            snapshot
                .branches
                .values()
                .filter_map(|branch| branch.suspension.as_ref()),
        )
        .any(|hold| {
            matches!(
                hold,
                openengine_cluster_protocol::RunSuspension::Wait { .. }
            )
        })
}

fn workflow_state(
    run_id: RunId,
    snapshot: &RunSnapshot,
    parked: bool,
) -> Result<RegisteredWorkflowState, Error> {
    let mut holds = snapshot
        .branches
        .values()
        .filter_map(|b| b.suspension.clone())
        .collect::<Vec<_>>();
    if let Some(hold) = &snapshot.suspension
        && !holds.contains(hold)
    {
        holds.push(hold.clone());
    }
    let inbox = snapshot
        .inbox_frontier_cut
        .map(|ledger_cut| {
            serde_json::to_value(crate::native_v2_request::inbox::InboxWaitSync {
                ledger_cut,
                active_holds: crate::native_v2_request::inbox::active_holds(snapshot),
            })
        })
        .transpose()
        .map_err(|_| Error::unavailable("invalid inbox frontier"))?;
    let entry = snapshot
        .registered_entry
        .as_ref()
        .filter(|(_, stamp)| stamp.is_none() && snapshot.phase == RunPhase::Running)
        .map(|(entry, _)| entry.clone());
    Ok(RegisteredWorkflowState {
        entry,
        run_id,
        part: snapshot.run_id.clone(),
        cursor: snapshot.cursor.clone(),
        holds,
        inbox,
        applied: snapshot.registered_decision.as_ref().map_or(0, |(n, _)| *n),
        parked,
    })
}

fn decision_error(error: NativeV2PlatformError) -> Error {
    match error {
        NativeV2PlatformError::InvalidRequest(message) => Error::invalid(message),
        other => project_platform_error(other),
    }
}
fn ledger_error(_: RunLedgerError) -> Error {
    Error::unavailable("ledger unavailable")
}

fn invalid_wake(params: &RunResumeParams, previous: &RunId, successor: &RunId) -> bool {
    params.from.is_some()
        || params.runtime.is_some()
        || params.answer_vector_id.is_some()
        || params.discard_workspace_changes.unwrap_or_default()
        || !openengine_cluster_protocol::is_canonical_uuid_v7(successor)
        || previous == successor
}
