use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use openengine_cluster_protocol::{FailureDiagnosticKind, MAX_SAFE_GENERATION, UnixTimestampMillis};
use tokio::sync::{broadcast, mpsc, watch, Notify};

use super::{
    DURABLE_OUTPUT_CAPACITY, DurableNodeEvent, LiveOutput, LiveOutputStream, NodeRunnerError,
    wait_for_cancellation,
};

/// Built-in providers emit at most four terminal-usage records per execution: the initial turn,
/// one provider continuation, and two correction turns. Mirroring the primary durable capacity
/// leaves generous headroom for custom drivers while keeping cancellation cleanup memory bounded.
pub(super) const CANCELLED_TERMINAL_CAPACITY: usize = DURABLE_OUTPUT_CAPACITY;
pub(super) const CANCELLED_TERMINAL_OVERFLOW_DETAIL: &str =
    "terminal events exceeded the cancellation-safe durable queue capacity";

const DIAGNOSTIC_TRUNCATION_MARKER: &str = " ... [middle truncated] ... ";

pub(crate) fn bounded_log_text(text: String, maximum_bytes: usize) -> String {
    let diagnostic = text
        .chars()
        .map(|character| match character {
            '\0' => '\u{fffd}',
            character if character.is_control() && !matches!(character, '\n' | '\t') => ' ',
            character => character,
        })
        .collect::<String>();
    if diagnostic.len() <= maximum_bytes {
        return diagnostic;
    }
    let content_bytes = maximum_bytes.saturating_sub(DIAGNOSTIC_TRUNCATION_MARKER.len());
    let prefix = utf8_prefix(&diagnostic, content_bytes / 2);
    let suffix = utf8_suffix(&diagnostic, content_bytes.saturating_sub(prefix.len()));
    format!("{prefix}{DIAGNOSTIC_TRUNCATION_MARKER}{suffix}")
}

fn utf8_prefix(value: &str, maximum_bytes: usize) -> &str {
    let mut end = maximum_bytes.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

fn utf8_suffix(value: &str, maximum_bytes: usize) -> &str {
    let mut start = value.len().saturating_sub(maximum_bytes);
    while !value.is_char_boundary(start) {
        start += 1;
    }
    &value[start..]
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AttachReceiveError {
    #[error("node output stream closed")]
    Closed,
    #[error("live attachment fell behind; reconnect through durable logs")]
    Lagged,
}

pub struct ReadOnlyAttach {
    receiver: broadcast::Receiver<LiveOutput>,
}

#[derive(Clone)]
pub struct LiveOutputSource {
    pub(super) output: broadcast::Sender<LiveOutput>,
}

impl LiveOutputSource {
    #[must_use]
    pub fn subscribe(&self) -> ReadOnlyAttach {
        ReadOnlyAttach {
            receiver: self.output.subscribe(),
        }
    }
}

pub(super) fn closed_live_attach() -> ReadOnlyAttach {
    let (output, receiver) = broadcast::channel(1);
    drop(output);
    ReadOnlyAttach { receiver }
}

#[derive(Default)]
pub(super) struct TerminalOverflow {
    usage: AtomicBool,
    diagnostics: AtomicBool,
}

/// Acknowledgement belongs to the trusted durable consumer, never the producer.
#[derive(Clone)]
pub(crate) struct DeliveryStateAcknowledgement {
    persisted: watch::Sender<u64>,
    observed: Arc<AtomicU64>,
}

impl DeliveryStateAcknowledgement {
    pub(crate) fn acknowledge(&self, generation: u64) -> Result<(), NodeRunnerError> {
        if generation > self.observed.load(Ordering::Acquire) {
            return Err(NodeRunnerError::Driver);
        }
        self.persisted.send_if_modified(|current| {
            if generation <= *current {
                return false;
            }
            *current = generation;
            true
        });
        Ok(())
    }
}

/// Lossless run-local bridge into the durable log writer.
///
/// Provider adapters emit bounded chunks while continuously draining the child process. The
/// bounded output queue applies backpressure until the durable consumer has persisted earlier
/// events. Once cancellation begins, usage metadata and errors take a bounded, nonblocking side
/// channel so process cleanup cannot deadlock behind a saturated output queue. Side-channel
/// overflow is reported immediately and becomes a trailing incomplete marker for the affected
/// metadata after both queues close and drain. Diagnostic loss never implies token-usage loss.
pub struct DurableOutput {
    pub(super) receiver: mpsc::Receiver<DurableNodeEvent>,
    pub(super) cancelled_terminal: mpsc::Receiver<DurableNodeEvent>,
    terminal_overflow: Arc<TerminalOverflow>,
    usage_incomplete_emitted: bool,
    diagnostics_incomplete_emitted: bool,
    saturated: Arc<Notify>,
    delivery_ack: DeliveryStateAcknowledgement,
}

impl DurableOutput {
    pub(super) fn new(
        receiver: mpsc::Receiver<DurableNodeEvent>,
        cancelled_terminal: mpsc::Receiver<DurableNodeEvent>,
        metadata: (
            Arc<TerminalOverflow>,
            Arc<Notify>,
            DeliveryStateAcknowledgement,
        ),
    ) -> Self {
        Self {
            receiver,
            cancelled_terminal,
            terminal_overflow: metadata.0,
            delivery_ack: metadata.2,
            usage_incomplete_emitted: false,
            diagnostics_incomplete_emitted: false,
            saturated: metadata.1,
        }
    }

    pub(crate) fn delivery_acknowledgement(&self) -> DeliveryStateAcknowledgement {
        self.delivery_ack.clone()
    }

    pub(crate) fn acknowledge_delivery_state(
        &self,
        generation: u64,
    ) -> Result<(), NodeRunnerError> {
        self.delivery_ack.acknowledge(generation)
    }

    pub(crate) async fn wait_until_saturated(&self) {
        if self.receiver.capacity() > 0 {
            self.saturated.notified().await;
        }
    }

    pub async fn recv(&mut self) -> Result<DurableNodeEvent, AttachReceiveError> {
        loop {
            if let Some(event) = self.try_recv() {
                return Ok(event);
            }
            match self.recv_pending().await {
                Some(event) => return Ok(event),
                None => {
                    if let Some(result) = self.closed_result() {
                        return result;
                    }
                }
            }
        }
    }

    fn closed_result(&mut self) -> Option<Result<DurableNodeEvent, AttachReceiveError>> {
        if !self.receiver.is_closed() || !self.cancelled_terminal.is_closed() {
            return None;
        }
        Some(
            self.try_recv()
                .or_else(|| self.take_overflow_marker())
                .ok_or(AttachReceiveError::Closed),
        )
    }

    fn try_recv(&mut self) -> Option<DurableNodeEvent> {
        let event = self
            .receiver
            .try_recv()
            .ok()
            .or_else(|| self.cancelled_terminal.try_recv().ok());
        event.map(|event| self.observe(event))
    }

    fn observe(&mut self, event: DurableNodeEvent) -> DurableNodeEvent {
        if let DurableNodeEvent::DeliveryState(state) = &event {
            self.delivery_ack
                .observed
                .fetch_max(state.generation.get(), Ordering::AcqRel);
        }
        if matches!(event, DurableNodeEvent::TokenUsage(None)) {
            self.usage_incomplete_emitted = true;
        }
        if matches!(&event, DurableNodeEvent::Output { output, .. }
            if output.diagnostic == Some(FailureDiagnosticKind::Incomplete))
        {
            self.diagnostics_incomplete_emitted = true;
        }
        event
    }

    fn take_overflow_marker(&mut self) -> Option<DurableNodeEvent> {
        if self.terminal_overflow.usage.swap(false, Ordering::AcqRel)
            && !self.usage_incomplete_emitted
        {
            self.usage_incomplete_emitted = true;
            return Some(DurableNodeEvent::TokenUsage(None));
        }
        if self
            .terminal_overflow
            .diagnostics
            .swap(false, Ordering::AcqRel)
            && !self.diagnostics_incomplete_emitted
        {
            self.diagnostics_incomplete_emitted = true;
            return Some(durable_output_event(LiveOutput::diagnostic(
                FailureDiagnosticKind::Incomplete,
                "Some diagnostic output was lost while execution was settling",
            )));
        }
        None
    }

    async fn recv_pending(&mut self) -> Option<DurableNodeEvent> {
        let event = match (
            self.receiver.is_closed(),
            self.cancelled_terminal.is_closed(),
        ) {
            (false, false) => tokio::select! {
                biased;
                event = self.receiver.recv() => event,
                event = self.cancelled_terminal.recv() => event,
            },
            (false, true) => self.receiver.recv().await,
            (true, false) => self.cancelled_terminal.recv().await,
            // Closure is monotonic. Recheck both queues only after observing that no sender can
            // race another enqueue; otherwise a terminal event sent between `try_recv` above and
            // these closure observations could be mistaken for an empty stream.
            (true, true) => return self.try_recv(),
        };
        event.map(|event| self.observe(event))
    }

    pub(crate) async fn recv_many(
        &mut self,
        events: &mut Vec<DurableNodeEvent>,
        limit: usize,
    ) -> usize {
        if limit == 0 {
            return 0;
        }
        let initial_len = events.len();
        let Ok(first) = self.recv().await else {
            return 0;
        };
        events.push(first);
        while events.len() - initial_len < limit {
            let Some(event) = self.try_recv() else {
                break;
            };
            events.push(event);
        }
        events.len() - initial_len
    }
}

#[derive(Clone)]
pub(super) struct DurableEventSender {
    delivery_ack: watch::Receiver<u64>,
    events: mpsc::Sender<DurableNodeEvent>,
    cancelled_terminal: mpsc::Sender<DurableNodeEvent>,
    cancelled_terminal_active: Arc<AtomicBool>,
    terminal_overflow: Arc<TerminalOverflow>,
    saturated: Arc<Notify>,
}

impl DurableEventSender {
    pub(super) async fn wait_delivery_ack(&self, generation: u64) -> Result<(), NodeRunnerError> {
        let mut ack = self.delivery_ack.clone();
        loop {
            if *ack.borrow_and_update() >= generation {
                return Ok(());
            }
            ack.changed()
                .await
                .map_err(|_| NodeRunnerError::DurableOutputClosed)?;
        }
    }

    pub(super) fn mark_diagnostics_incomplete(&self) {
        self.terminal_overflow
            .diagnostics
            .store(true, Ordering::Release);
    }

    pub(super) async fn send(
        &self,
        event: DurableNodeEvent,
        mut cancellation: watch::Receiver<bool>,
    ) -> Result<(), NodeRunnerError> {
        if matches!(&event, DurableNodeEvent::Output { output, .. } if output.stream == LiveOutputStream::Error || output.diagnostic.is_some())
        {
            return self.send_terminal(event, cancellation).await;
        }
        tokio::select! {
            biased;
            _ = wait_for_cancellation(&mut cancellation) => Err(NodeRunnerError::Cancelled),
            result = self.events.send(event) => {
                result.map_err(|_| NodeRunnerError::DurableOutputClosed)?;
                self.notify_if_saturated();
                Ok(())
            }
        }
    }

    pub(super) async fn send_terminal(
        &self,
        event: DurableNodeEvent,
        mut cancellation: watch::Receiver<bool>,
    ) -> Result<(), NodeRunnerError> {
        if self.cancelled_terminal_active.load(Ordering::Acquire) {
            return self.try_send_cancelled_terminal(event);
        }
        match self.events.try_send(event) {
            Ok(()) => {
                self.notify_if_saturated();
                Ok(())
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Err(NodeRunnerError::DurableOutputClosed),
            Err(mpsc::error::TrySendError::Full(event)) => {
                let permit = self.events.reserve();
                tokio::pin!(permit);
                tokio::select! {
                    biased;
                    _ = wait_for_cancellation(&mut cancellation) => {
                        self.cancelled_terminal_active.store(true, Ordering::Release);
                        self.try_send_cancelled_terminal(event)
                    },
                    result = &mut permit => {
                        let permit = result.map_err(|_| NodeRunnerError::DurableOutputClosed)?;
                        permit.send(event);
                        self.notify_if_saturated();
                        Ok(())
                    }
                }
            }
        }
    }

    fn try_send_cancelled_terminal(&self, event: DurableNodeEvent) -> Result<(), NodeRunnerError> {
        match self.cancelled_terminal.try_send(event) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(NodeRunnerError::DurableOutputClosed),
            Err(mpsc::error::TrySendError::Full(event)) => {
                match event {
                    DurableNodeEvent::TokenUsage(_) => &self.terminal_overflow.usage,
                    DurableNodeEvent::Output { .. }
                    | DurableNodeEvent::DeliveryState(_)
                    | DurableNodeEvent::DeliveryProgress(_) => &self.terminal_overflow.diagnostics,
                }
                .store(true, Ordering::Release);
                Err(NodeRunnerError::DriverDetail(
                    CANCELLED_TERMINAL_OVERFLOW_DETAIL.to_owned(),
                ))
            }
        }
    }

    fn notify_if_saturated(&self) {
        if self.events.capacity() == 0 {
            self.saturated.notify_one();
        }
    }
}

pub(super) fn durable_event_channel() -> (DurableEventSender, DurableOutput) {
    durable_event_channel_with_capacity(DURABLE_OUTPUT_CAPACITY)
}

pub(super) fn durable_event_channel_with_capacity(
    capacity: usize,
) -> (DurableEventSender, DurableOutput) {
    let (events, receiver) = mpsc::channel(capacity);
    let (cancelled_terminal, cancelled_terminal_receiver) =
        mpsc::channel(CANCELLED_TERMINAL_CAPACITY);
    let cancelled_terminal_active = Arc::new(AtomicBool::new(false));
    let terminal_overflow = Arc::new(TerminalOverflow::default());
    let saturated = Arc::new(Notify::new());
    let (persisted, delivery_ack) = watch::channel(0);
    let acknowledgement = DeliveryStateAcknowledgement {
        persisted,
        observed: Arc::new(AtomicU64::new(0)),
    };
    (
        DurableEventSender {
            delivery_ack,
            events,
            cancelled_terminal,
            cancelled_terminal_active,
            terminal_overflow: terminal_overflow.clone(),
            saturated: saturated.clone(),
        },
        DurableOutput::new(
            receiver,
            cancelled_terminal_receiver,
            (terminal_overflow, saturated, acknowledgement),
        ),
    )
}

pub(super) fn durable_output_event(output: LiveOutput) -> DurableNodeEvent {
    DurableNodeEvent::Output {
        output,
        timestamp: current_timestamp(),
    }
}

pub(crate) fn current_timestamp() -> UnixTimestampMillis {
    let milliseconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map_or(1, |duration| {
            u64::try_from(duration.as_millis())
                .unwrap_or(MAX_SAFE_GENERATION)
                .min(MAX_SAFE_GENERATION)
        })
        .max(1);
    UnixTimestampMillis::new(milliseconds).unwrap_or(UnixTimestampMillis::MIN)
}

impl ReadOnlyAttach {
    pub async fn recv(&mut self) -> Result<LiveOutput, AttachReceiveError> {
        self.receiver.recv().await.map_err(|error| match error {
            broadcast::error::RecvError::Closed => AttachReceiveError::Closed,
            broadcast::error::RecvError::Lagged(_) => AttachReceiveError::Lagged,
        })
    }
}

#[cfg(test)]
#[path = "output/tests.rs"]
mod tests;
