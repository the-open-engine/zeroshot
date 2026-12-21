//! A harness's stream-json stdin as the channel for user messages sent while a turn runs: the
//! prompt first, then each message the adapter sends at a tool call.
//!
//! The harness reports on stdout when it takes a message into the conversation, and a message
//! still queued when a turn ends starts a further turn with a result of its own. Each adapter
//! says when its harness takes a message and how it reports that.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::mpsc;

use crate::active_memory::hooks::ActiveMemoryHooks;
use crate::native_v2_capsule::provider_process::LiveInput;

/// Maximum wait for a sent message's acknowledgement after a turn result. Closing stdin then
/// leaves delivery unconfirmed: a steer has no receipt and remains due.
const UNREPORTED_AFTER_RESULT: Duration = if cfg!(test) {
    Duration::from_millis(500)
} else {
    Duration::from_secs(60)
};

/// What the stdin side of a turn learns from stdout.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum TurnSignal {
    /// The harness took this user message from stdin into the conversation.
    Replayed(String),
    /// The harness took the oldest message it has not reported yet, without naming it.
    Taken,
    /// A main-loop turn ended with a result.
    Result,
}

pub(crate) struct LiveTurn {
    /// Messages selected at this execution's tool calls.
    pub(crate) messages: mpsc::UnboundedReceiver<String>,
    pub(crate) signals: mpsc::UnboundedReceiver<TurnSignal>,
    /// Where a shown steer is receipted: the run's hooks and this execution.
    pub(crate) receipts: Option<(Arc<ActiveMemoryHooks>, u64)>,
    /// The harness's own stdin line for one user message.
    pub(crate) encode: fn(&str) -> Vec<u8>,
}

/// Stdin after the prompt. It closes after a result with every sent message reported, when
/// stdout ends, or when the post-result acknowledgement deadline expires. The deadline bounds a
/// wait for missing acknowledgements without receipting the pending steers.
pub(crate) fn live(turn: LiveTurn) -> LiveInput<'static> {
    let state = State {
        turn,
        unreported: Vec::new(),
        messages_open: true,
        ended: None,
    };
    futures_util::stream::unfold(state, |mut state| async move {
        let message = state.next().await?;
        Some((message, state))
    })
    .boxed()
}

struct State {
    turn: LiveTurn,
    /// Messages written to stdin that the harness has not reported yet, oldest first.
    unreported: Vec<String>,
    messages_open: bool,
    /// When a turn ended while messages were unreported.
    ended: Option<tokio::time::Instant>,
}

impl State {
    async fn next(&mut self) -> Option<Vec<u8>> {
        loop {
            let unreported = async {
                match self.ended {
                    Some(ended) => tokio::time::sleep_until(ended + UNREPORTED_AFTER_RESULT).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                // A message that is waiting when a result arrives is written first. In any other
                // order the result would close stdin over a message its tool call handed over.
                biased;
                message = self.turn.messages.recv(), if self.messages_open => match message {
                    Some(text) => {
                        let line = (self.turn.encode)(&text);
                        self.unreported.push(text);
                        return Some(line);
                    }
                    None => self.messages_open = false,
                },
                signal = self.turn.signals.recv() => match signal? {
                    TurnSignal::Replayed(text) => self.reported(&text).await,
                    TurnSignal::Taken => {
                        if let Some(text) = self.unreported.first().cloned() {
                            self.reported(&text).await;
                        }
                    }
                    TurnSignal::Result if self.unreported.is_empty() => return None,
                    TurnSignal::Result => self.ended = Some(tokio::time::Instant::now()),
                },
                () = unreported => return None,
            }
        }
    }

    async fn reported(&mut self, text: &str) {
        let Some(at) = self.unreported.iter().position(|sent| sent == text) else {
            // The prompt, which is no sent message.
            return;
        };
        self.unreported.remove(at);
        // The queued message starts or joins a turn whose result is still to come.
        self.ended = None;
        if let Some((hooks, execution)) = &self.turn.receipts {
            // Text that is no steer, such as a memory lesson, has no receipt to record.
            hooks.steer_shown(*execution, text).await;
        }
    }
}

#[cfg(test)]
mod tests;
