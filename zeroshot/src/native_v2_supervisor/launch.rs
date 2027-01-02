//! A launch is recorded like an ordinary dispatch. The host owns admission,
//! credentials, durable deduplication and observation across physical controllers.
use super::*;
use crate::native_v2_request::launch::{
    self as launch, LaunchError, LaunchReply, LaunchVisit, RunLaunchController,
};
use openengine_cluster_protocol::{RunRelationship, RunSuspension};

type Result<T> = std::result::Result<T, NativeV2SupervisorError>;

impl NativeV2Supervisor {
    fn launches(&self) -> Result<&dyn RunLaunchController> {
        self.launch_controller
            .as_deref()
            .ok_or(LaunchError::Unsupported.into())
    }

    fn visit(
        &self,
        program: &RunProgram,
        reference: &ExecutionRef,
        input: &Value,
    ) -> Result<LaunchVisit> {
        launch::from_execution(
            program
                .admitted
                .public_run_id
                .as_ref()
                .unwrap_or(&self.run_id),
            &program.admitted.graph.root,
            reference,
            input,
        )
        .map_err(|_| NativeV2SupervisorError::InvalidState)
    }

    pub(super) async fn execute_launch(
        &self,
        program: &RunProgram,
        dispatch: &Dispatch,
        boundary: Option<&crate::full_v1_reducer::ExecutionBoundary>,
    ) -> Result<()> {
        if !self
            .record_dispatches(std::slice::from_ref(dispatch))
            .await?
        {
            return Ok(());
        }
        let reference = &dispatch.reference;
        let Ok(visit) = self.visit(program, reference, &dispatch.input) else {
            return self
                .refuse_launch(reference, "invalid launch selection")
                .await;
        };
        let Some(reply) = self.submit(&visit).await? else {
            return Ok(());
        };
        if let (RunRelationship::Handoff, LaunchReply::Accepted { run_id }) = (visit.kind, &reply) {
            return self
                .park_branch(
                    reference.execution,
                    boundary
                        .ok_or(NativeV2SupervisorError::InvalidState)?
                        .clone(),
                    RunSuspension::Handoff {
                        node: reference.node.clone(),
                        child_run_id: run_id.clone(),
                        handoff_children: Vec::new(),
                        created_at: (self.wall_clock)(),
                    },
                )
                .await;
        }
        self.complete_launch(program, reference, reply).await
    }

    async fn submit(&self, visit: &LaunchVisit) -> Result<Option<LaunchReply>> {
        let mut stop = self.resolution_stop.subscribe();
        let mut delay = Duration::from_millis(200);
        let controller = self.launches()?;
        while !*stop.borrow() {
            tokio::select! {
                _ = stop.changed()=>return Ok(None),
                result=controller.sync(visit)=> match result{
                    Err(LaunchError::Unavailable) => {},
                    reply=>return Ok(Some(reply?)),
                }
            }
            tokio::select! { _=stop.changed()=>return Ok(None), _=tokio::time::sleep(delay)=>{} }
            delay = (delay * 2).min(Duration::from_secs(5));
        }
        Ok(None)
    }

    pub(super) async fn sync_handoffs(
        &self,
        program: &RunProgram,
        snapshot: &RunSnapshot,
    ) -> Result<bool> {
        for (id, branch) in &snapshot.branches {
            let Some(RunSuspension::Handoff { child_run_id, .. }) = &branch.suspension else {
                continue;
            };
            let node = &snapshot.executions[id];
            let visit = self.visit(program, &node.reference, &node.input)?;
            let reply = match self.launches()?.sync(&visit).await {
                Err(LaunchError::Unavailable) => continue,
                other => other?,
            };
            match &reply {
                LaunchReply::Accepted { run_id } if run_id == child_run_id => continue,
                LaunchReply::Succeeded { run_id, .. } | LaunchReply::Failed { run_id, .. }
                    if run_id == child_run_id => {}
                _ => return Err(LaunchError::Obsolete.into()),
            }
            self.complete_launch(program, &node.reference, reply)
                .await?;
            // Reduce before consuming another receipt. A race may have selected its winner.
            return Ok(true);
        }
        Ok(false)
    }

    async fn complete_launch(
        &self,
        program: &RunProgram,
        reference: &ExecutionRef,
        reply: LaunchReply,
    ) -> Result<()> {
        let node = crate::native_v2_request::find(&program.admitted.graph.root, &reference.node)
            .ok_or(NativeV2SupervisorError::InvalidState)?;
        let kind = RunRelationship::from_worker(node.worker.as_str())
            .ok_or(NativeV2SupervisorError::InvalidState)?;
        let output = match (kind, reply) {
            (_, LaunchReply::Refused { .. }) => {
                return self
                    .refuse_launch(reference, "controller refused the invocation")
                    .await;
            }
            (
                RunRelationship::Trigger,
                LaunchReply::Accepted { run_id }
                | LaunchReply::Succeeded { run_id, .. }
                | LaunchReply::Failed { run_id, .. },
            ) => serde_json::json!({"runId":run_id}),
            (_, LaunchReply::Succeeded { output, .. }) => output,
            (_, LaunchReply::Failed { .. }) => {
                return self.refuse_launch(reference, "handoff child failed").await;
            }
            (_, LaunchReply::Accepted { .. } | LaunchReply::UploadInputs) => {
                return Err(NativeV2SupervisorError::InvalidState);
            }
        };
        let Ok(output) = crate::full_v1_reducer::project_payload(&node.output, &output) else {
            return self.refuse_launch(reference, "missing child output").await;
        };
        if node.output.validate_value(&output).is_err() {
            return self.refuse_launch(reference, "invalid child output").await;
        }
        let outcome =
            launch::outcome(kind, output).map_err(|_| NativeV2SupervisorError::InvalidState)?;
        self.ledger
            .append(
                &self.run_id,
                logging::completion_events(
                    NodeCompletion {
                        reference: reference.clone(),
                        outcome,
                    },
                    None,
                    None,
                )?,
            )
            .await?;
        Ok(())
    }

    async fn refuse_launch(&self, reference: &ExecutionRef, cause: &str) -> Result<()> {
        let outcome = WorkerOutcome::declared_failure(WorkerErrorCode::Refusal);
        self.ledger
            .append(
                &self.run_id,
                logging::completion_events(
                    NodeCompletion {
                        reference: reference.clone(),
                        outcome,
                    },
                    None,
                    Some(cause),
                )?,
            )
            .await?;
        Ok(())
    }

    pub(super) async fn abandon_handoff(
        &self,
        program: &RunProgram,
        node: &NodeSnapshot,
    ) -> Result<()> {
        if matches!(node.state, NodeState::SuspendedHandoff { .. }) {
            let visit = self.visit(program, &node.reference, &node.input)?;
            self.launches()?.abandon(&visit).await?;
        }
        Ok(())
    }

    pub(super) async fn reconcile_returns(
        &self,
        program: &RunProgram,
        snapshot: &RunSnapshot,
        retained: &[ExecutionId],
    ) -> Result<()> {
        if retained.is_empty() {
            return Ok(());
        }
        let mut returns = Vec::new();
        let prior: BTreeMap<_, _> = snapshot
            .execution_seed
            .iter()
            .map(|entry| (entry.execution, entry))
            .collect();
        for id in retained {
            let visit = if let Some(node) = snapshot.executions.get(id) {
                self.visit(program, &node.reference, &node.input)?
            } else {
                let entry = prior.get(id).ok_or(NativeV2SupervisorError::InvalidState)?;
                let reference = ExecutionRef {
                    origin_run_id: entry.origin_run_id.clone(),
                    public_run_id: snapshot.public_run_id.clone(),
                    run_id: snapshot.run_id.clone(),
                    node: entry.occurrence.node.clone(),
                    node_instance: entry.node_instance,
                    execution: *id,
                };
                self.visit(program, &reference, &entry.input)?
            };
            if visit.launch.workspace.returns_changes() {
                returns.push(visit);
            }
        }
        if !returns.is_empty() {
            self.launches()?
                .reconcile(
                    &returns,
                    launch::Reconciliation {
                        run_id: self.run_id.clone(),
                        ledger: self.ledger.clone(),
                        cancellation: self.resolution_stop.subscribe(),
                    },
                )
                .await?;
        }
        Ok(())
    }
}
