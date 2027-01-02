//! A coordinator owns one accepted visit. It never holds a workspace lease.
use super::*;
use std::process::Stdio;
use crate::execution::platform;
use crate::v2_run_ledger::{NodeState, RunPhase};

#[doc(hidden)]
pub const LOCAL_COORDINATOR_MODE: &str = "__zeroshot-launch-coordinator";

#[cfg(test)]
#[path = "coordinator_tests.rs"]
mod tests;

impl LocalCliBackend {
    pub(super) fn ensure_coordinator(
        &self,
        child: &RunId,
        native: Option<&BTreeMap<String, String>>,
    ) -> ResultOf<()> {
        validate_local_run_id(child)?;
        if ControllerLease::probe(&self.launch_storage(child).join("coordinator.lock"))
            .is_ok_and(|probe| probe.held)
        {
            return Ok(());
        }
        let mut command = Command::new(&self.executable);
        command
            .arg(LOCAL_COORDINATOR_MODE)
            .arg(&self.state_root)
            .arg(child.as_str())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env_clear();
        copy_minimal_process_environment(&mut command)?;
        for key in [
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "XDG_CONFIG_HOME",
            "GH_CONFIG_DIR",
            "GLAB_CONFIG_DIR",
            "AZURE_CONFIG_DIR",
            "SSH_AUTH_SOCK",
            "GIT_SSH",
            "GIT_SSH_COMMAND",
            "GIT_SSH_VARIANT",
        ]
        .iter()
        .chain(crate::source_code_provider::adapters::core::network::NETWORK_FIELDS)
        .copied()
        {
            if let Some(value) = native.and_then(|env| env.get(key)) {
                command.env(key, value);
            }
        }
        platform::spawn_controller(&mut command, LocalControllerMode::Detached)
            .map_err(local_io)?;
        Ok(())
    }

    pub(in crate::native_v2_cli::local) fn recover_launches(&self) -> ResultOf<()> {
        if let Some(db) = Journal::read(&self.state_root)? {
            for id in db.pending()? {
                self.ensure_coordinator(&id, None)?;
            }
        }
        Ok(())
    }

    async fn boot_child(&self, entry: &Entry) -> ResultOf<()> {
        let id = &entry.child;
        let paths = self.paths(id)?;
        if paths.storage().exists() {
            if self
                .successor_claim_is_live_or_admitted(id, paths.storage(), self.ready_timeout)
                .await?
            {
                return Ok(());
            }
            // Only this visit's fenced coordinator can reclaim a failed, unadmitted startup.
            std::fs::remove_dir_all(paths.storage()).map_err(local_io)?;
        }
        let mut backend = self.clone();
        let intent = &entry.intent;
        let workspace = &intent.workspace;
        crate::native_v2_local::validate_workspace_state(workspace, &self.state_root)
            .map_err(local_error)?;
        let mut native = native_forge::capture_native_environment(workspace)?;
        let submission = intent.submission.clone();
        if !nodes(&submission.graph.root).is_empty() {
            backend.launches = Some(Arc::new(read_catalog(
                &self.state_root,
                &intent.visit.parent_run_id,
            )?));
        }
        let store = LocalConnectionStore::new(self.state_root.clone());
        let environment = store.resolve_submission(&submission, &Default::default())?;
        let git_credentials = environment.resolve_git_source().await?;
        let (github_token, github_token_file) =
            crate::native_v2_local::take_github_authority(&mut native, None, workspace, workspace)
                .map_err(local_error)?;
        let delivery_validator =
            crate::native_v2_local::take_delivery_validator(&mut native, workspace)
                .map_err(local_error)?;
        let local_branch = submission
            .source
            .as_ref()
            .filter(|_| {
                crate::native_v2_admission::delivery_mode(&submission.graph.root)
                    == Some(crate::native_v2_delivery::DeliveryMode::Push)
            })
            .map(|source| source.branch.as_str().to_owned());
        let prepared = PreparedLocalRun {
            run_id: id.clone(),
            delivery_run_id: id.clone(),
            submission,
            environment,
            original_input: intent.original_input.clone(),
            github_token,
            github_token_file,
            git_credentials,
            delivery_validator,
            workspace: workspace.to_owned(),
            local_branch,
            invoking_workspace: None,
            request_digest: None,
            workspace_revision: None,
            native_environment: native,
        };
        crate::native_v2_local::check_forge_access(&prepared, &self.state_root)
            .await
            .map_err(local_error)?;
        let db = Journal::open(&self.state_root)?;
        if db.entry(id)?.is_none_or(|e| e.cancelled) || db.held(id)? {
            return Ok(());
        }
        Box::pin(backend.start_prepared_controller(prepared)).await?;
        Ok(())
    }

    async fn current(&self, root: &RunId) -> ResultOf<RunStatusResult> {
        let family = self.lineage(root).await?;
        self.read_recorded_status(RunStatusParams::new(family.current().clone()))
            .await
    }

    async fn wake(&self, part: &RunId) -> ResultOf<()> {
        let mut params = RunResumeParams::new(part.clone());
        params.part_id = part.clone();
        params.successor_run_id = RunId::new(uuid::Uuid::now_v7().to_string());
        Box::pin(self.resume_local(params, false)).await?;
        Ok(())
    }

    /// A dispatch can be accepted before its hold is committed. A successor,
    /// however, owns only the exact holds it retained when starting.
    async fn parent_needs_child(&self, entry: &Entry, db: &Journal) -> ResultOf<bool> {
        let child = &entry.child;
        let visit = &entry.intent.visit;
        let family = self.lineage(&visit.parent_run_id).await?;
        let part = family.current();
        let stored = self
            .history_ledger(part)?
            .get(part)
            .await?
            .ok_or_else(|| local_message("parent ledger unavailable"))?;
        let snapshot = &stored.snapshot;
        if snapshot.phase == RunPhase::Admitted {
            // Prior executions have not yet been installed on the new part.
            return Ok(false);
        }
        let owned = matches!(snapshot.phase, RunPhase::Running | RunPhase::Suspended)
            && !snapshot.force_stop_requested
            && snapshot.executions.values().any(|node| {
                node.reference.node == visit.node
                    && node.reference.public_execution().is_ok_and(|id| id == visit.execution)
                    && (matches!(node.state, NodeState::Active)
                        || matches!(
                            snapshot.branches.get(&node.reference.execution)
                                .and_then(|branch| branch.suspension.as_ref()),
                            Some(RunSuspension::Handoff { child_run_id, .. }) if child_run_id == child
                        ))
            });
        if !owned {
            if entry.cancelled || entry.result.is_some() {
                db.done(child)?;
            } else {
                db.cancel(child)?;
            }
            return Ok(false);
        }
        let settled = entry.cancelled || entry.result.is_some();
        if let Some(hold @ (RunSuspension::Handoff { .. } | RunSuspension::Wait { .. })) =
            &snapshot.suspension
            && (settled
                || hold
                    .due_at()
                    .is_some_and(|due| due <= crate::native_v2_runner::current_timestamp()))
            && !db.held(&visit.parent_run_id)?
        {
            self.wake(part).await?;
        }
        Ok(!settled)
    }

    async fn child_controller_live(&self, child: &RunId) -> ResultOf<bool> {
        let storage = self.run_storage(child)?;
        if storage.exists() {
            self.successor_claim_is_live_or_admitted(child, &storage, Duration::ZERO)
                .await
        } else {
            Ok(false)
        }
    }

    async fn cancel_child(&self, entry: &Entry, db: &Journal) -> ResultOf<()> {
        let child = &entry.child;
        if let Ok(status) = self.current(child).await {
            if !matches!(status.status, RunStatus::Finished { .. }) {
                self.force_local(RunForceParams {
                    part_id: Some(status.run_id.clone()),
                    run_id: status.run_id,
                })
                .await?;
                // Re-read the current part to confirm terminal cleanup before retiring the visit.
                return Ok(());
            }
        } else if self.child_controller_live(child).await? {
            return Ok(());
        }
        if entry.intent.visit.kind == RunRelationship::Handoff {
            self.parent_needs_child(entry, db).await?;
            return Ok(());
        }
        db.done(child)
    }

    async fn ensure_started(&self, entry: &Entry, db: &Journal) -> ResultOf<bool> {
        let child = &entry.child;
        if db.held(child)? {
            return Ok(false);
        }
        if let Err(error) = Box::pin(self.boot_child(entry)).await {
            if !self.child_controller_live(child).await? {
                db.settle(
                    child,
                    &Outcome {
                        reply: LaunchReply::Failed {
                            run_id: child.clone(),
                            reason: error.to_string().chars().take(512).collect(),
                        },
                        receipt: None,
                    },
                )?;
            }
            return Ok(false);
        }
        Ok(self.run_storage(child)?.exists())
    }

    async fn tick(&self, entry: &Entry, booted: &mut bool) -> ResultOf<()> {
        let child = &entry.child;
        let attached = entry.intent.visit.kind == RunRelationship::Handoff;
        let db = Journal::open(&self.state_root)?;
        if entry.cancelled {
            return self.cancel_child(entry, &db).await;
        }
        if attached && !self.parent_needs_child(entry, &db).await? {
            return Ok(());
        }
        if entry.result.is_some() {
            return db.done(child);
        }
        if !*booted {
            *booted = self.ensure_started(entry, &db).await?;
            if !*booted {
                return Ok(());
            }
        }
        if !attached {
            return db.done(child);
        }
        self.observe_child(entry, &db).await
    }

    async fn observe_child(&self, entry: &Entry, db: &Journal) -> ResultOf<()> {
        let child = &entry.child;
        let status = self.current(child).await?;
        if let RunStatus::Finished {
            terminal_result,
            metadata,
        } = status.status
        {
            let reply = match terminal_result {
                TerminalResult::Succeeded { output } => {
                    match files::receive(self, entry, output, &metadata.artifacts) {
                        Ok(output) => LaunchReply::Succeeded {
                            run_id: child.clone(),
                            output,
                        },
                        Err(_) => LaunchReply::Failed {
                            run_id: child.clone(),
                            reason: "handoff artifact unavailable".into(),
                        },
                    }
                }
                TerminalResult::Failed { reason, .. } => LaunchReply::Failed {
                    run_id: child.clone(),
                    reason: reason.as_str().into(),
                },
            };
            return db.settle(
                child,
                &Outcome {
                    reply,
                    receipt: metadata.delivery_receipt,
                },
            );
        }
        if !db.held(child)?
            && db.paused(child)?
            && matches!(
                status.status,
                RunStatus::Suspended {
                    suspension: RunSuspension::Command { .. },
                    ..
                }
            )
        {
            self.wake(&status.run_id).await?;
            db.pause_child(child, false)?;
        }
        if db.held(child)?
            && matches!(
                status.status,
                RunStatus::Running {
                    suspend_requested: false,
                    ..
                }
            )
        {
            let transport = self.connect_run(&status.run_id, false).await?;
            db.pause_child(child, true)?;
            ClusterClient::new(transport.as_ref())
                .run_suspend(RunStatusParams::new(status.run_id))
                .await
                .map_err(protocol_error)?;
        }
        Ok(())
    }
}

#[doc(hidden)]
pub async fn run_coordinator(root: PathBuf, child: RunId) -> ResultOf<()> {
    validate_local_run_id(&child)?;
    let directory = std::env::current_dir().map_err(local_io)?;
    let mut backend = LocalCliBackend::new(
        root,
        std::env::current_exe().map_err(local_io)?,
        directory,
        "git".into(),
    );
    backend.coordinator = true;
    let _lease =
        match ControllerLease::acquire(backend.launch_storage(&child).join("coordinator.lock")) {
            Ok(lease) => lease,
            Err(ControllerLeaseError::Held) => return Ok(()),
            Err(error) => return Err(local_error(error)),
        };
    let mut booted = false;
    loop {
        let Some(entry) = Journal::open(&backend.state_root)?.entry(&child)? else {
            return Ok(());
        };
        if entry.done {
            return Ok(());
        }
        let delay = match Box::pin(backend.tick(&entry, &mut booted)).await {
            Ok(()) => Duration::from_millis(150),
            Err(_) => Duration::from_secs(1),
        };
        sleep(delay).await;
    }
}
