//! Controls target the selected public run. A paused ancestor owns a separate
//! hold on every attached descendant, including visits still waiting to start.
use super::*;
use openengine_cluster_protocol::{RunMetadata, RunResumeResult};

impl LocalCliBackend {
    fn managed(&self, id: &RunId) -> ResultOf<bool> {
        if self.run_storage(id)?.join(CATALOG).is_file() {
            return Ok(true);
        }
        Ok(match Journal::read(&self.state_root)? {
            Some(db) => db.entry(id)?.is_some_and(|entry| !entry.done),
            None => false,
        })
    }

    pub(in crate::native_v2_cli::local) fn pause_launches(&self, id: &RunId) -> ResultOf<bool> {
        if !self.managed(id)? {
            return Ok(false);
        }
        Journal::open(&self.state_root)?.hold(id)?;
        self.recover_launches()?;
        Ok(true)
    }

    pub(in crate::native_v2_cli::local) fn stop_launches(&self, id: &RunId) -> ResultOf<()> {
        if self.managed(id)? {
            Journal::open(&self.state_root)?.cancel(id)?;
            self.recover_launches()?;
        }
        Ok(())
    }

    pub(in crate::native_v2_cli::local) fn release_launches(
        &self,
        root: &RunId,
        part: &RunId,
        status: &RunStatus,
    ) -> ResultOf<Option<RunResumeResult>> {
        if !self.managed(root)? {
            return Ok(None);
        }
        let db = Journal::open(&self.state_root)?;
        let released = db.release(root)?;
        self.recover_launches()?;
        if db.held(root)?
            || (released
                && matches!(
                    status,
                    RunStatus::Suspended {
                        suspension: RunSuspension::Handoff { .. },
                        ..
                    }
                ))
        {
            return Ok(Some(RunResumeResult {
                run_id: root.clone(),
                current_part_id: part.clone(),
                resumed_from: part.clone(),
            }));
        }
        Ok(None)
    }

    /// Before the per-run ledger is initialized, the committed queue receipt is
    /// authoritative. Never synthesize a fallback for an unreadable admission.
    pub(in crate::native_v2_cli::local) async fn queued(
        &self,
        id: &RunId,
    ) -> ResultOf<Option<RunStatusResult>> {
        let Some(db) = Journal::read(&self.state_root)? else {
            return Ok(None);
        };
        let Some(entry) = db.entry(id)? else {
            return Ok(None);
        };
        if self
            .local_successor_was_admitted(&self.paths(id)?.ledger(), id)
            .await?
        {
            return Ok(None);
        }
        let status = if entry.cancelled
            || matches!(
                entry.result.map(|r| r.reply),
                Some(LaunchReply::Failed { .. })
            ) {
            let reason = if entry.cancelled {
                "force_stopped"
            } else {
                "startup_failed"
            };
            RunStatus::Finished {
                terminal_result: TerminalResult::Failed {
                    reason: openengine_cluster_protocol::EnumLabel::new(reason)
                        .map_err(local_error)?,
                    context: None,
                },
                metadata: RunMetadata::default(),
            }
        } else {
            RunStatus::Admitted {}
        };
        let submission = entry.intent.submission;
        Ok(Some(RunStatusResult {
            run_id: id.clone(),
            part_id: id.clone(),
            current_part_id: id.clone(),
            title: submission.title,
            source: submission.source,
            workspace: submission.workspace,
            context_sources: submission.context_sources,
            size: openengine_cluster_protocol::RunSize::new("host").map_err(local_error)?,
            at_cursor: openengine_cluster_protocol::Cursor::new("v2:0"),
            status,
            delivery_status: None,
            controller: None,
            workspace_recovery: Default::default(),
            steering: Default::default(),
        }))
    }

    pub(in crate::native_v2_cli::local) async fn append_queued(
        &self,
        runs: &mut Vec<RunStatusResult>,
    ) -> ResultOf<()> {
        let Some(db) = Journal::read(&self.state_root)? else {
            return Ok(());
        };
        for id in db.visible()? {
            if !runs.iter().any(|run| run.run_id == id)
                && let Some(status) = self.queued(&id).await?
            {
                runs.push(status);
            }
        }
        Ok(())
    }
}
