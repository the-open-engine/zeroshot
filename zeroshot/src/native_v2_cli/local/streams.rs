//! Bridge separate local controller transports using the cursors issued by logical reads.
use super::*;
use super::super::{CliSubscription, CliSubscriptionItem};
use crate::native_v2_observability::lineage::{
    run_position, RunLineage, StreamSelection, UnrecordedCut,
};
use openengine_cluster_protocol::{Cursor, RunStatus, SubscriptionCloseReason, TokenUsage};

#[async_trait]
pub(super) trait PartStream: Send + Sync + Clone + 'static {
    type Event: Send + 'static;
    const WAIT_AT_SUSPENSION: bool;
    async fn open(
        &self,
        backend: &LocalCliBackend,
    ) -> Result<ChannelSubscription<Self::Event>, NativeV2CliError>;
    fn log_params(&self) -> Option<RunLogsParams>;
    fn bounded(&mut self, through: Option<Cursor>);
    fn part(&self) -> Option<&RunId>;
    fn run(&self) -> &RunId;
    fn cursor(&self) -> Option<&Cursor>;
    fn scoped(&self, part: RunId, cursor: Option<Cursor>, exact: bool) -> Self;
    fn publish(event: &mut Self::Event, root: &RunId, qualify: bool);
    fn execution(&self) -> Option<openengine_cluster_protocol::ExecutionRef>;
    fn execution_filter(&self) -> bool {
        self.execution().is_some()
    }
    fn whole_run(&self) -> bool {
        self.part().is_none()
    }
    fn event_cursor(event: &Self::Event) -> &Cursor;
    fn settled_status(_event: &Self::Event) -> bool {
        false
    }
    fn add_usage(
        event: &mut Self::Event,
        previous: Option<&TokenUsage>,
    ) -> Result<(), NativeV2CliError>;
}

macro_rules! part_stream {
    ($params:ty, $event:ty, $inspect:ident, $wait:literal,  $filter:expr, $selection:expr, $bound:expr, $usage:expr $(, $status:ident)?) => {
        #[async_trait]
        impl PartStream for $params {
            type Event = $event;
            const WAIT_AT_SUSPENSION: bool = $wait;
            async fn open(
                &self,
                backend: &LocalCliBackend,
            ) -> Result<ChannelSubscription<Self::Event>, NativeV2CliError> {
                backend.$inspect(self.clone()).await
            }
            fn log_params(&self) -> Option<RunLogsParams> { ($selection)(self) }
            fn bounded(&mut self, through: Option<Cursor>) { ($bound)(self, through) }
            fn part(&self) -> Option<&RunId> {
                self.part_id.as_ref()
            }
            fn run(&self) -> &RunId {
                &self.run_id
            }
            fn cursor(&self) -> Option<&Cursor> {
                self.from_cursor.as_ref()
            }
            fn scoped(&self, part: RunId, cursor: Option<Cursor>, exact: bool) -> Self {
                let mut params = self.clone();
                params.part_id = exact.then(|| part.clone());
                params.run_id = part;
                params.from_cursor = cursor;
                params
            }
            fn publish(event: &mut Self::Event, root: &RunId, qualify: bool) {
                event.run_id = root.clone();
                if qualify {
                    event.cursor = run_position(root, &event.part_id, &event.cursor);
                    $(if let super::super::CliRunStatus::Target(status) = &mut event.$status {
                        crate::native_v2_observability::lineage::scope_diagnostic_cursors(root, &event.part_id, status);
                        crate::native_v2_observability::lineage::scope_publications(root, status);
                    })?
                }
            }
            $(fn settled_status(event: &Self::Event) -> bool {
                matches!(&event.$status, super::super::CliRunStatus::Target(RunStatus::Finished { .. } | RunStatus::Suspended { .. }))
            })?
            fn event_cursor(event: &Self::Event) -> &Cursor { &event.cursor }
            fn execution(&self) -> Option<openengine_cluster_protocol::ExecutionRef> {
                ($filter)(self)
            }
            fn add_usage(
                event: &mut Self::Event,
                previous: Option<&TokenUsage>,
            ) -> Result<(), NativeV2CliError> {
                ($usage)(event, previous)
            }
        }
    };
}

part_stream!(
    RunWatchParams,
    CliRunWatchEventNotification,
    inspect_watch,
    true,
    |_: &RunWatchParams| None,
    |_: &RunWatchParams| None,
    |_: &mut RunWatchParams, _: Option<Cursor>| {},
    |event: &mut CliRunWatchEventNotification, previous| {
        if let super::super::CliRunStatus::Target(
            RunStatus::Finished { metadata, .. } | RunStatus::Suspended { metadata, .. },
        ) = &mut event.status
        {
            crate::v2_run_ledger::merge_usage(&mut metadata.token_usage, previous)?;
        }
        Ok(())
    },
    status
);
part_stream!(
    RunLogsParams,
    RunLogEventNotification,
    inspect_logs,
    false,
    |p: &RunLogsParams| p.execution.clone(),
    |p: &RunLogsParams| Some(p.clone()),
    |p: &mut RunLogsParams, through: Option<Cursor>| {
        p.tail = None;
        p.no_follow = through.is_some();
        p.through_cursor = through;
    },
    |_, _| Ok(())
);

struct StreamProjection {
    through: Option<Cursor>,
    delivered: Option<Cursor>,
    root: RunId,
    qualify: bool,
    previous: Option<TokenUsage>,
    aggregate: bool,
}

impl StreamProjection {
    async fn refresh(
        &mut self,
        backend: &LocalCliBackend,
        next: &RunId,
    ) -> Result<(), NativeV2CliError> {
        let current = backend.lineage(next).await?;
        let latest = backend
            .history_timeline(&current, UnrecordedCut::Refuse)
            .await?;
        if self.qualify
            && latest
                .position(&self.root, self.delivered.clone())
                .is_none()
        {
            return Err(NativeV2CliError::HistoryReset);
        }
        if self.aggregate {
            self.previous = backend.previous_usage(&current, next).await?;
        }
        self.through = latest
            .ranges
            .iter()
            .find(|range| &range.part_id == next && next != current.current())
            .map(|range| range.through_cursor.clone());
        Ok(())
    }
}

/// Forward events until a durable end-of-part marker. A disconnect goes back to
/// the caller's reconnect loop with its last delivered cursor.
async fn forward_part<P: PartStream>(
    stream: &mut ChannelSubscription<P::Event>,
    sender: &tokio::sync::mpsc::Sender<Result<CliSubscriptionItem<P::Event>, NativeV2CliError>>,
    projection: &mut StreamProjection,
) -> Result<bool, NativeV2CliError> {
    while let Some(item) = stream.next().await? {
        match item {
            CliSubscriptionItem::Event(mut event) => {
                if projection.through.as_ref().is_some_and(|through| {
                    crate::v2_run_ledger::cursor_sequence(P::event_cursor(&event)).ok()
                        > crate::v2_run_ledger::cursor_sequence(through).ok()
                }) {
                    return Ok(true);
                }
                if projection.through.is_some() && P::settled_status(&event) {
                    continue;
                }
                P::add_usage(&mut event, projection.previous.as_ref())?;
                P::publish(&mut event, &projection.root, projection.qualify);
                let delivered = P::event_cursor(&event).clone();
                if sender
                    .send(Ok(CliSubscriptionItem::Event(event)))
                    .await
                    .is_err()
                {
                    return Ok(false);
                }
                projection.delivered = Some(delivered);
            }
            CliSubscriptionItem::Closed {
                reason: SubscriptionCloseReason::Done,
            } => return Ok(true),
            other => {
                let _ = sender.send(Ok(other)).await;
                return Ok(false);
            }
        }
    }
    Ok(false)
}

impl LocalCliBackend {
    pub(super) async fn selected_logs(
        &self,
        mut params: RunLogsParams,
    ) -> Result<ChannelSubscription<RunLogEventNotification>, NativeV2CliError> {
        let (chain, _) = self
            .select_part(&params.run_id, params.part_id.as_ref(), false)
            .await?;
        let timeline = if params.part_id.is_none() {
            Some(self.history_timeline(&chain, UnrecordedCut::Refuse).await?)
        } else {
            None
        };
        let receipt = crate::native_v2_observability::log_selection::select::<NativeV2CliError, _>(
            &params,
            timeline.as_ref(),
            timeline.is_some(),
            |id| self.history_ledger(id),
        )
        .await?;
        params.tail = None;
        params.from_cursor = Some(receipt.at_cursor.clone());
        params.through_cursor = receipt.through_cursor.clone();
        let stream = self.run_stream(params).await?;
        let _ = stream.replay.set(receipt);
        Ok(stream)
    }

    pub(super) async fn run_stream<P: PartStream>(
        &self,
        params: P,
    ) -> Result<ChannelSubscription<P::Event>, NativeV2CliError> {
        let (chain, _) = self.select_part(params.run(), params.part(), false).await?;
        let mut position = chain.stream_position(
            params.run(),
            StreamSelection::new(params.part(), params.execution_filter()),
            params.cursor().cloned(),
        )?;
        let timeline = self.stream_timeline(&params, &chain).await?;
        if let Some(timeline) = &timeline {
            let (at, cursor) = timeline
                .position(params.run(), params.cursor().cloned())
                .ok_or(crate::v2_run_ledger::RunLedgerError::InvalidCursor)?;
            position = (timeline.ranges[at].part_id.clone(), Some(cursor));
        }
        if let (Some(execution), Some(timeline)) = (params.execution(), &timeline) {
            let owner = crate::native_v2_observability::lineage::execution_range::<
                NativeV2CliError,
                _,
            >(timeline, &execution, |id| self.history_ledger(id))
            .await?;
            let current = timeline
                .ranges
                .iter()
                .position(|range| range.part_id == position.0)
                .ok_or(crate::v2_run_ledger::RunLedgerError::InvalidCursor)?;
            let range = &timeline.ranges[owner];
            position = (
                range.part_id.clone(),
                if current < owner {
                    Some(range.after_cursor.clone())
                } else if current > owner {
                    Some(range.through_cursor.clone())
                } else {
                    position.1
                },
            );
        }
        let stop = params
            .log_params()
            .and_then(|p| p.through_cursor)
            .map(|cursor| -> Result<_, NativeV2CliError> {
                if let Some(timeline) = &timeline {
                    let (at, local) = timeline
                        .position(params.run(), Some(cursor))
                        .ok_or(crate::v2_run_ledger::RunLedgerError::InvalidCursor)?;
                    Ok((timeline.ranges[at].part_id.clone(), local))
                } else {
                    Ok((position.0.clone(), cursor))
                }
            })
            .transpose()?;
        let (mut part, after) = position;
        let mut through = timeline.as_ref().and_then(|timeline| {
            timeline
                .ranges
                .iter()
                .find(|range| range.part_id == part && &part != chain.current())
                .map(|range| range.through_cursor.clone())
        });
        if let Some((last, cursor)) = &stop
            && last == &part
        {
            through = Some(cursor.clone());
        }
        let aggregate = P::WAIT_AT_SUSPENSION && params.part().is_none();
        let previous = if aggregate {
            self.previous_usage(&chain, &part).await?
        } else {
            None
        };
        let follow = params.whole_run() && params.execution().is_none();
        let mut scoped = params.scoped(part.clone(), after, !follow);
        scoped.bounded(stop.as_ref().and(through.clone()));
        let mut stream = scoped.open(self).await?;
        let mut projection = StreamProjection {
            through,
            delivered: params.cursor().cloned(),
            root: chain.root().clone(),
            qualify: params.part().is_none(),
            previous,
            aggregate,
        };
        let backend = self.clone();
        Ok(ChannelSubscription::recorded(move |sender| async move {
            let outcome = async {
                loop {
                    if !forward_part::<P>(&mut stream, &sender, &mut projection).await? {
                        return Ok(());
                    }
                    if stop.as_ref().is_some_and(|(last, _)| last == &part) {
                        let _ = sender
                            .send(Ok(CliSubscriptionItem::Closed {
                                reason: SubscriptionCloseReason::Done,
                            }))
                            .await;
                        return Ok(());
                    }
                    let next = backend
                        .stream_successor(&part, (follow, P::WAIT_AT_SUSPENSION))
                        .await?;
                    let Some(next) = next else {
                        let _ = sender
                            .send(Ok(CliSubscriptionItem::Closed {
                                reason: SubscriptionCloseReason::Done,
                            }))
                            .await;
                        return Ok(());
                    };
                    projection.refresh(&backend, &next).await?;
                    part = next;
                    if let Some((last, cursor)) = &stop
                        && last == &part
                    {
                        projection.through = Some(cursor.clone());
                    }
                    let mut scoped = params.scoped(part.clone(), None, false);
                    scoped.bounded(stop.as_ref().and(projection.through.clone()));
                    stream = scoped.open(&backend).await?;
                }
            }
            .await;
            if let Err(error) = outcome {
                let item = match error {
                    NativeV2CliError::HistoryReset => Ok(CliSubscriptionItem::Closed {
                        reason: SubscriptionCloseReason::HistoryReset,
                    }),
                    error => Err(error),
                };
                let _ = sender.send(item).await;
            }
        }))
    }

    async fn stream_timeline<P: PartStream>(
        &self,
        params: &P,
        chain: &RunLineage,
    ) -> Result<
        Option<crate::native_v2_observability::history::timeline::RunHistoryTimeline>,
        NativeV2CliError,
    > {
        if params.whole_run() {
            self.history_timeline(chain, UnrecordedCut::Refuse)
                .await
                .map(Some)
        } else {
            Ok(None)
        }
    }

    async fn stream_successor(
        &self,
        part: &RunId,
        (follow, wait): (bool, bool),
    ) -> Result<Option<RunId>, NativeV2CliError> {
        if follow {
            self.next_stream_part(part, wait).await
        } else {
            Ok(None)
        }
    }

    pub(super) async fn next_stream_part(
        &self,
        part: &RunId,
        wait: bool,
    ) -> Result<Option<RunId>, NativeV2CliError> {
        loop {
            let chain = self.lineage(part).await?;
            let timeline = self.history_timeline(&chain, UnrecordedCut::Refuse).await?;
            let index = timeline
                .ranges
                .iter()
                .position(|range| &range.part_id == part)
                .ok_or(NativeV2CliError::HistoryReset)?;
            if let Some(next) = timeline.ranges.get(index + 1) {
                return Ok(Some(next.part_id.clone()));
            }
            if !wait {
                return Ok(None);
            }
            let status = self
                .read_recorded_status(RunStatusParams::new(part.clone()))
                .await?;
            if !matches!(status.status, RunStatus::Suspended { .. }) {
                return Ok(None);
            }
            sleep(Duration::from_millis(300)).await;
        }
    }
}

impl From<crate::native_v2_observability::NativeV2ObservationError> for NativeV2CliError {
    fn from(error: crate::native_v2_observability::NativeV2ObservationError) -> Self {
        use crate::native_v2_observability::NativeV2ObservationError as Error;
        match error {
            Error::Ledger(error) => error.into(),
            Error::HistoryReset => Self::HistoryReset,
            Error::InvalidLogSelection => Self::Usage(error.to_string()),
            error => local_error(error),
        }
    }
}
