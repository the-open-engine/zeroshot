use super::*;

pub struct RunWatchSubscription {
    pub(super) follow: Option<RunFollow>,
    pub(super) ledger: Arc<dyn RunLedger>,
    pub(super) runtime: RuntimeObservation,
    pub(super) subscription_id: SubscriptionId,
    pub(super) run_id: RunId,
    pub(super) scanned_through: Cursor,
    pub(super) projection: RunSnapshot,
    /// Earlier parts are merged into published metadata, independently of this part's replay.
    pub(super) previous_usage: Option<TokenUsage>,
    pub(super) after: u64,
    pub(super) pending: VecDeque<RunWatchEventNotification>,
}

impl RunWatchSubscription {
    async fn refresh(&mut self) -> Result<ReplayProgress, NativeV2ObservationError> {
        let tail = self
            .ledger
            .snapshot_and_tail(&self.run_id, Some(&self.scanned_through))
            .await?;
        let mut tail = tail;
        clip_tail(self.follow.as_ref(), &self.run_id, &mut tail)?;
        self.enqueue(&tail.events)?;
        replay_progress(
            &self.runtime,
            &tail,
            &mut self.scanned_through,
            self.follow
                .as_ref()
                .and_then(|scope| scope.through(&self.run_id)),
        )
    }
}

pub struct RunLogsSubscription {
    pub(super) follow: Option<RunFollow>,
    pub(super) ledger: Arc<dyn RunLedger>,
    pub(super) runtime: RuntimeObservation,
    pub(super) subscription_id: SubscriptionId,
    pub(super) run_id: RunId,
    pub(super) execution: Option<ExecutionId>,
    pub(super) through: Option<Cursor>,
    pub(super) scanned_through: Cursor,
    pub(super) pending: VecDeque<RunLogEventNotification>,
}

impl RunLogsSubscription {
    async fn refresh(&mut self) -> Result<ReplayProgress, NativeV2ObservationError> {
        let tail = self
            .ledger
            .snapshot_and_tail(&self.run_id, Some(&self.scanned_through))
            .await?;
        let mut tail = tail;
        clip_tail(self.follow.as_ref(), &self.run_id, &mut tail)?;
        let through = self.through.as_ref().or_else(|| {
            self.follow
                .as_ref()
                .and_then(|scope| scope.through(&self.run_id))
        });
        if let Some(through) = through {
            let upper = cursor_sequence(through)?;
            tail.events
                .retain(|event| cursor_sequence(&event.cursor).is_ok_and(|at| at <= upper));
        }
        for stored in &tail.events {
            if let Some(notification) = log_notification(
                &self.subscription_id,
                &tail.snapshot,
                self.execution,
                stored,
            )? {
                self.pending.push_back(notification);
            }
        }
        replay_progress(&self.runtime, &tail, &mut self.scanned_through, through)
    }
}

pub(super) fn clip_tail(
    scope: Option<&RunFollow>,
    part: &RunId,
    tail: &mut crate::v2_run_ledger::SnapshotAndTail,
) -> Result<(), NativeV2ObservationError> {
    if let Some(through) = scope.and_then(|scope| scope.through(part)) {
        let upper = cursor_sequence(through)?;
        tail.events
            .retain(|record| cursor_sequence(&record.cursor).is_ok_and(|at| at <= upper));
    }
    Ok(())
}

struct ReplayProgress {
    caught_up: bool,
    finished: bool,
    suspended: bool,
}

fn replay_progress(
    runtime: &RuntimeObservation,
    tail: &crate::v2_run_ledger::SnapshotAndTail,
    scanned_through: &mut Cursor,
    through: Option<&Cursor>,
) -> Result<ReplayProgress, NativeV2ObservationError> {
    if let Some(last) = tail.events.last() {
        *scanned_through = last.cursor.clone();
    }
    let caught_up = scanned_through == through.unwrap_or(&tail.snapshot.cursor);
    let physically_finished = runtime.observe_finished(&tail.snapshot)?;
    let finished = (through.is_some() || physically_finished) && caught_up;
    Ok(ReplayProgress {
        caught_up,
        finished,
        suspended: tail.snapshot.phase == RunPhase::Suspended,
    })
}

#[async_trait]
trait DurableSubscription {
    type Notification: Send;

    fn pending(&mut self) -> &mut VecDeque<Self::Notification>;
    fn obsolete_settlement(&self, _event: &Self::Notification) -> bool {
        false
    }
    async fn refresh_subscription(&mut self) -> Result<ReplayProgress, NativeV2ObservationError>;
}

macro_rules! durable_subscription {
    ($subscription:ty, $notification:ty $(, $status:ident)?) => {
        impl $subscription {
            /// Replays only the head captured by a read-only local inspector, without waiting
            /// for a controller or inventing a terminal event.
            pub(crate) async fn recv_recorded(
                &mut self,
                through: &Cursor,
            ) -> Result<Option<$notification>, NativeV2ObservationError> {
                let head = cursor_sequence(through)?;
                loop {
                    if let Some(event) = self.pending.pop_front() {
                        return Ok((cursor_sequence(&event.cursor)? <= head).then_some(event));
                    }
                    if cursor_sequence(&self.scanned_through)? >= head {
                        return Ok(None);
                    }
                    self.refresh().await?;
                }
            }

            /// Returns one bounded batch of currently durable notifications.
            pub async fn read_available(
                &mut self,
            ) -> Result<Vec<$notification>, NativeV2ObservationError> {
                self.refresh_follow().await?;
                if self.pending.is_empty() {
                    self.refresh_subscription().await?;
                }
                let mut events: Vec<_> = self.pending.drain(..).collect();
                events.retain(|event| !self.obsolete_settlement(event));
                for event in &mut events {
                    self.project_identity(event);
                }
                Ok(events)
            }

            /// Waits for a durable notification. Dropping an observer cannot stop execution.
            pub async fn recv(
                &mut self,
            ) -> Result<Option<$notification>, NativeV2ObservationError> {
                self.refresh_follow().await?;
                let mut event = recv_durable(self).await?;
                if let Some(event) = &mut event {
                    self.project_identity(event);
                }
                Ok(event)
            }

            async fn refresh_follow(&mut self) -> Result<(), NativeV2ObservationError> {
                let Some(scope) = &mut self.follow else {
                    return Ok(());
                };
                let restart = match scope.refresh().await {
                    // Drain already readable evidence before reporting source unavailability.
                    // A confirmed rewind must still retire buffered notifications immediately.
                    Err(error) if !self.pending.is_empty()
                        && !matches!(error, NativeV2ObservationError::HistoryReset) => return Ok(()),
                    result => result?,
                };
                if let Some((part, cursor)) = restart {
                    self.restart_after(part, cursor).await?;
                }
                Ok(())
            }

            fn project_identity(&mut self, event: &mut $notification) {
                if let Some(scope) = &mut self.follow {
                    scope.delivered(&event.part_id, &event.cursor);
                    event.run_id = scope.root.clone();
                    if scope.qualify {
                        event.cursor = lineage::run_position(&scope.root, &event.part_id, &event.cursor);
                        $(lineage::scope_diagnostic_cursors(&scope.root, &event.part_id, &mut event.$status);
                          lineage::scope_publications(&scope.root, &mut event.$status);)?
                    }
                }
            }
        }

        #[async_trait]
        impl DurableSubscription for $subscription {
            type Notification = $notification;

            fn pending(&mut self) -> &mut VecDeque<Self::Notification> {
                &mut self.pending
            }
            $(fn obsolete_settlement(&self, event: &Self::Notification) -> bool {
                self.follow.as_ref().and_then(|scope| scope.through(&self.run_id)).is_some()
                    && matches!(&event.$status, RunStatus::Finished { .. } | RunStatus::Suspended { .. })
            })?


            async fn refresh_subscription(
                &mut self,
            ) -> Result<ReplayProgress, NativeV2ObservationError> {
                // A rewind can retire a source that never reached a terminal marker. Check
                // before reading more of that source, including execution-filtered streams.
                self.refresh_follow().await?;
                let next = match &self.follow {
                    Some(scope) => scope.advance(&self.run_id)?,
                    None => None,
                };
                let mut progress = self.refresh().await?;
                if progress.finished
                    && self.pending.is_empty()
                    && let Some(scope) = &self.follow
                {
                    if let Some(next) = next {
                        self.enter_part(next).await?;
                        progress.finished = false;
                        progress.caught_up = false;
                    } else if progress.suspended && scope.follows_suspensions() {
                        progress.finished = false;
                    }
                }
                Ok(progress)
            }
        }
    };
}

durable_subscription!(RunWatchSubscription, RunWatchEventNotification, status);
durable_subscription!(RunLogsSubscription, RunLogEventNotification);

async fn recv_durable<S>(
    subscription: &mut S,
) -> Result<Option<S::Notification>, NativeV2ObservationError>
where
    S: DurableSubscription + Send,
{
    loop {
        if let Some(event) = subscription.pending().pop_front() {
            if subscription.obsolete_settlement(&event) {
                continue;
            }
            return Ok(Some(event));
        }
        let progress = subscription.refresh_subscription().await?;
        if let Some(event) = subscription.pending().pop_front() {
            if subscription.obsolete_settlement(&event) {
                continue;
            }
            return Ok(Some(event));
        }
        if progress.finished {
            return Ok(None);
        }
        if progress.caught_up {
            tokio::time::sleep(POLL_INTERVAL).await;
        } else {
            tokio::task::yield_now().await;
        }
    }
}

pub struct RunAttachSubscription {
    pub(super) subscription_id: SubscriptionId,
    pub(super) run_id: RunId,
    pub(super) execution: PublicExecutionRef,
    pub(super) initial_working: bool,
    pub(super) settled: bool,
    pub(super) receiver: ReadOnlyAttach,
}

impl RunAttachSubscription {
    pub async fn recv(&mut self) -> Result<RunAttachEventNotification, NativeV2ObservationError> {
        let event = if self.initial_working {
            self.initial_working = false;
            AgentAttachEvent::Working {}
        } else {
            match self.receiver.recv().await {
                Ok(output) => AgentAttachEvent::Output {
                    text: bounded_attach_output(&output.text),
                },
                Err(AttachReceiveError::Closed) if !self.settled => {
                    self.settled = true;
                    AgentAttachEvent::Settled {}
                }
                Err(AttachReceiveError::Closed) => {
                    return Err(NativeV2ObservationError::AttachClosed);
                }
                Err(AttachReceiveError::Lagged) => {
                    return Err(NativeV2ObservationError::AttachLagged);
                }
            }
        };
        Ok(RunAttachEventNotification {
            subscription_id: self.subscription_id.clone(),
            part_id: self.run_id.clone(),
            run_id: self.run_id.clone(),
            execution: self.execution.clone(),
            event,
        })
    }
}
