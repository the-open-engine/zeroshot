//! Retained history uses the same directory boundary and lineage as other local readers.
use super::*;
use crate::native_v2_cli::RunHistoryCommand;
use crate::native_v2_observability::history::{self, RunHistoryService};
use crate::native_v2_observability::history::status::RuntimeStatusReader;
use crate::native_v2_observability::history::timeline::TimelinePageRequest;
use crate::native_v2_observability::lineage::{UnrecordedCut, split_cursor};
use crate::v2_run_ledger::{cursor_for, cursor_sequence};

impl LocalCliBackend {
    pub(super) async fn read_history(
        &self,
        command: RunHistoryCommand,
    ) -> Result<serde_json::Value, NativeV2CliError> {
        if command.definition && command.after.is_some() {
            return Err(NativeV2CliError::Usage(
                "--definition cannot be combined with --after".into(),
            ));
        }
        let run = command.run;
        history::validate_run_id(&run.run_id)?;
        let (family, mut part, timeline) = self
            .read_history_target(
                run.target.as_deref(),
                (&run.run_id, run.part_id.as_ref()),
                UnrecordedCut::Refuse,
            )
            .await?;
        let offset = if command.definition {
            None
        } else if let Some(timeline) = &timeline {
            let offset = timeline
                .position(&run.run_id, command.after.clone())
                .ok_or_else(history::invalid_cursor)?;
            part = timeline.ranges[offset.0].part_id.clone();
            Some(offset)
        } else {
            None
        };
        // Hold the guard through every asynchronous service read, including controller observation.
        let (paths, _directory) = self.recorded_storage(&part)?;
        let ledger = Arc::new(SqliteRunLedger::open_read_only(paths.ledger())?);
        let service = RunHistoryService::with_sources(
            ledger,
            Default::default(),
            Some(RuntimeStatusReader::Local(self.state_root.clone())),
        );
        if command.definition {
            let mut definition = service.definition(&part).await?;
            if timeline.is_some() {
                let previous = self.previous_usage(&family, &part).await?;
                crate::v2_run_ledger::merge_usage(
                    &mut definition.metadata.token_usage,
                    previous.as_ref(),
                )?;
            }
            let definition = serde_json::to_value(definition)?;
            return match timeline {
                Some(timeline) => timeline
                    .definition(family.root(), family.current(), definition)
                    .ok_or_else(|| history::unavailable().into()),
                None => Ok(definition),
            };
        }
        if let (Some(timeline), Some(offset)) = (timeline, offset) {
            return Ok(service
                .timeline_page(
                    &timeline,
                    TimelinePageRequest {
                        run_id: family.root(),
                        current_part: family.current(),
                        offset,
                        head: None,
                    },
                )
                .await?);
        }
        let after = match command.after {
            Some(cursor) => match split_cursor(&cursor) {
                Some((owner, local)) if owner == part => Some(local),
                Some(_) => return Err(history::invalid_cursor().into()),
                None => Some(cursor),
            },
            None => None,
        };
        if let Some(cursor) = &after
            && !cursor_sequence(cursor).is_ok_and(|sequence| cursor_for(sequence) == *cursor)
        {
            return Err(history::invalid_cursor().into());
        }
        Ok(serde_json::to_value(service.page(&part, after).await?)?)
    }
}

pub(super) fn history_error(error: NativeV2CliError) -> NativeV2CliError {
    match error {
        NativeV2CliError::RunNotFound { .. } => history::not_found().into(),
        NativeV2CliError::Ledger(error) => history::ledger_error(error).into(),
        NativeV2CliError::Local(_) => history::unavailable().into(),
        error => error,
    }
}
