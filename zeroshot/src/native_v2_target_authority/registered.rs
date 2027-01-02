//! A registered assignment remains one controller ledger. Its local handoff
//! continuations append whole ledgers. Only this relay boundary translates
//! between local positions and the assignment's continuous evidence sequence.
use super::NativeV2PlatformController;
use crate::native_v2_observability::{
    history::{self, HistoryError, HistoryPage, RunDefinition, RunHistoryService, RuntimeFailure},
    lineage::{UnrecordedCut, resolve_position, run_position, failure_context, diagnostic_cursors},
};
use crate::native_v2_platform::platform_backend_error;
use crate::v2_run_ledger::{RunLedgerError, cursor_for, cursor_sequence, initial_cursor};
use openengine_cluster_protocol::{
    Cursor, FailureContext, RunId, RunStatus, RunStatusResult, TerminalResult,
};
use openengine_cluster_server::BackendError;
use serde_json::json;

pub(crate) struct Assignment {
    // Exclusive start of each local ledger. Only the last ledger can grow.
    segments: Vec<(RunId, u64)>,
    head: Cursor,
}

fn invalid() -> BackendError {
    platform_backend_error(RunLedgerError::InvalidCursor.into())
}

impl Assignment {
    pub(crate) async fn load(
        controller: &NativeV2PlatformController,
        root: &RunId,
    ) -> Result<Self, BackendError> {
        let (_, _, timeline) = controller
            .read_history_target(root, None, UnrecordedCut::Refuse)
            .await?;
        Self::new(timeline.ok_or_else(invalid)?).ok_or_else(invalid)
    }

    pub(super) async fn open<'a>(
        controller: &NativeV2PlatformController,
        root: &RunId,
        positions: impl IntoIterator<Item = &'a mut Cursor>,
    ) -> Result<Self, BackendError> {
        let assignment = Self::load(controller, root).await?;
        for position in positions {
            assignment.local(position)?;
        }
        Ok(assignment)
    }

    fn new(timeline: history::timeline::RunHistoryTimeline) -> Option<Self> {
        if timeline.revision.get() != 1 || !timeline.validate() {
            return None;
        }
        let mut head = 0u64;
        let mut segments = Vec::with_capacity(timeline.ranges.len());
        for range in timeline.ranges {
            if range.after_cursor != initial_cursor() {
                return None;
            }
            segments.push((range.part_id, head));
            head = head.checked_add(cursor_sequence(&range.through_cursor).ok()?)?;
        }
        i64::try_from(head).ok()?;
        Some(Self {
            segments,
            head: cursor_for(head),
        })
    }

    fn root(&self) -> &RunId {
        &self.segments[0].0
    }

    fn select(&self, cursor: &Cursor) -> Option<(&RunId, u64, Cursor)> {
        let at = cursor_sequence(cursor).ok()?;
        if cursor_for(at) != *cursor {
            return None;
        }
        // At a boundary, resume strictly after the predecessor's final event.
        let (part, offset) = self.segments.iter().rev().find(|(_, start)| *start <= at)?;
        Some((part, *offset, cursor_for(at - offset)))
    }

    pub(crate) fn local(&self, cursor: &mut Cursor) -> Result<(), BackendError> {
        let root = self.root();
        let (_, sequence) =
            resolve_position(root, std::slice::from_ref(root), cursor).ok_or_else(invalid)?;
        let (owner, _, local) = self.select(&sequence).ok_or_else(invalid)?;
        *cursor = run_position(root, owner, &local);
        Ok(())
    }

    pub(super) fn project(&self, cursor: &mut Cursor) -> Result<(), BackendError> {
        let root = self.root();
        for (part, start) in &self.segments {
            if let Some((_, local)) = resolve_position(root, std::slice::from_ref(part), cursor) {
                *cursor = run_position(root, root, &shift(*start, &local).ok_or_else(invalid)?);
                return Ok(());
            }
        }
        Err(invalid())
    }

    pub(super) fn status(&self, status: &mut RunStatus) -> Result<(), BackendError> {
        if let Some(context) = failure_context(status) {
            for cursor in diagnostic_cursors(context) {
                self.project(cursor)?;
            }
        }
        Ok(())
    }

    pub(crate) async fn project_status(
        controller: &NativeV2PlatformController,
        status: &mut RunStatusResult,
    ) -> Result<(), BackendError> {
        Self::project_receipt(
            controller,
            (&status.run_id, &status.part_id),
            &mut status.at_cursor,
            &mut status.status,
        )
        .await
    }

    pub(super) async fn project_receipt(
        controller: &NativeV2PlatformController,
        (root, part): (&RunId, &RunId),
        cursor: &mut Cursor,
        status: &mut RunStatus,
    ) -> Result<(), BackendError> {
        // A cached terminal failure must reach the controller even while the
        // ledger is unreadable. Retain its original opaque evidence position.
        if root == part
            || controller
                .observations()
                .public_runtime_failures(root)
                .iter()
                .any(|(failure, _)| failure.run_id == *part)
        {
            return Ok(());
        }
        let assignment = Self::load(controller, root).await?;
        assignment.project(cursor)?;
        assignment.status(status)
    }

    pub(super) async fn definition(
        &self,
        service: &RunHistoryService,
    ) -> Result<RunDefinition, HistoryError> {
        let (part, start) = self.segments.last().ok_or_else(history::unavailable)?;
        let mut definition = service.definition(part).await?;
        definition.run_id = self.root().clone();
        definition.created_at = history::created_at(self.root());
        definition.workspace_recovery = None;
        definition.cursor = shift(*start, &definition.cursor).ok_or_else(history::unavailable)?;
        definition.history.cursor = definition.cursor.clone();
        if let Some(TerminalResult::Failed {
            context: Some(context),
            ..
        }) = &mut definition.terminal
        {
            shift_diagnostics(*start, context)?;
        }
        shift_failure(*start, &mut definition.runtime_failure)?;
        Ok(definition)
    }

    pub(super) async fn page(
        &self,
        service: &RunHistoryService,
        after: Option<Cursor>,
    ) -> Result<HistoryPage, HistoryError> {
        let (part, offset, local) = self
            .select(&after.unwrap_or_else(initial_cursor))
            .ok_or_else(history::invalid_cursor)?;
        let mut page = service.page(part, Some(local)).await?;
        for record in &mut page.events {
            let cursor = Cursor::new(record["cursor"].as_str().ok_or_else(history::unavailable)?);
            record["cursor"] = json!(shift(offset, &cursor).ok_or_else(history::unavailable)?);
            let event = &mut record["event"];
            if matches!(
                event["kind"].as_str(),
                Some("terminal" | "primary_graph_completed")
            ) && let Some(value) = event
                .pointer_mut("/result/context")
                .filter(|v| !v.is_null())
            {
                let mut context: FailureContext =
                    serde_json::from_value(value.take()).map_err(|_| history::unavailable())?;
                shift_diagnostics(offset, &mut context)?;
                *value = json!(context);
            }
        }
        for record in &mut page.control {
            record.cursor = shift(offset, &record.cursor).ok_or_else(history::unavailable)?;
        }
        shift_failure(offset, &mut page.runtime_failure)?;
        page.next_cursor = shift(offset, &page.next_cursor).ok_or_else(history::unavailable)?;
        if self.segments.last().is_some_and(|(head, _)| head == part) {
            // The live ledger can advance between resolving lineage and reading the page.
            page.head_cursor = shift(offset, &page.head_cursor).ok_or_else(history::unavailable)?;
        } else {
            page.head_cursor = self.head.clone();
            page.complete = page.next_cursor == page.head_cursor;
            page.finished = false;
        }
        Ok(page)
    }
}

fn shift(offset: u64, cursor: &Cursor) -> Option<Cursor> {
    let at = offset.checked_add(cursor_sequence(cursor).ok()?)?;
    i64::try_from(at).ok()?;
    Some(cursor_for(at))
}

fn shift_diagnostics(offset: u64, context: &mut FailureContext) -> Result<(), HistoryError> {
    for cursor in diagnostic_cursors(context) {
        *cursor = shift(offset, cursor).ok_or_else(history::unavailable)?;
    }
    Ok(())
}

fn shift_failure(offset: u64, failure: &mut Option<RuntimeFailure>) -> Result<(), HistoryError> {
    if let Some(failure) = failure {
        failure.at_cursor = shift(offset, &failure.at_cursor).ok_or_else(history::unavailable)?;
        if let Some(context) = &mut failure.context {
            shift_diagnostics(offset, context)?;
        }
    }
    Ok(())
}

use async_trait::async_trait;
use openengine_cluster_protocol::SubscriptionCloseReason;
use openengine_cluster_server::native_v2::{
    RunSubscriptionItem, RunSubscriptionSource, RunSubscriptionStream,
};
use std::sync::Arc;

type Project<E> = fn(&Assignment, &mut E) -> Result<(), BackendError>;

struct RegisteredStream<E> {
    assignment: Assignment,
    controller: Arc<NativeV2PlatformController>,
    stream: RunSubscriptionStream<E>,
    project: Project<E>,
}

impl Assignment {
    pub(super) fn stream<E: Send + 'static>(
        self,
        controller: Arc<NativeV2PlatformController>,
        stream: RunSubscriptionStream<E>,
        project: Project<E>,
    ) -> RunSubscriptionStream<E> {
        RunSubscriptionStream::new(RegisteredStream {
            assignment: self,
            controller,
            stream,
            project,
        })
    }
}

#[async_trait]
impl<E: Send> RunSubscriptionSource<E> for RegisteredStream<E> {
    async fn next(&mut self) -> Option<RunSubscriptionItem<E>> {
        let mut item = self.stream.next().await?;
        if let RunSubscriptionItem::Event(event) = &mut item
            && (self.project)(&self.assignment, event).is_err()
        {
            // The subscription can outlive a suspension. Only refresh when its
            // first event from a newly committed successor arrives.
            if let Ok(updated) = Assignment::load(&self.controller, self.assignment.root()).await
                && (self.project)(&updated, event).is_ok()
            {
                self.assignment = updated;
            } else {
                return Some(RunSubscriptionItem::Closed {
                    reason: SubscriptionCloseReason::SourceUnavailable,
                });
            }
        }
        Some(item)
    }
}
