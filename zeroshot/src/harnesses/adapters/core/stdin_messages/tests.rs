use futures_util::{FutureExt, StreamExt};
use tokio::sync::mpsc;

use super::{LiveTurn, TurnSignal, live};

struct Turn {
    messages: mpsc::UnboundedSender<String>,
    signals: mpsc::UnboundedSender<TurnSignal>,
    stdin: crate::native_v2_capsule::provider_process::LiveInput<'static>,
}

fn turn() -> Turn {
    let (messages, sent) = mpsc::unbounded_channel();
    let (signals, turn_signals) = mpsc::unbounded_channel();
    Turn {
        messages,
        signals,
        stdin: live(LiveTurn {
            messages: sent,
            signals: turn_signals,
            receipts: None,
            encode: |text| text.as_bytes().to_vec(),
        }),
    }
}

fn text(line: &[u8]) -> String {
    String::from_utf8(line.to_vec()).unwrap()
}

#[tokio::test]
async fn stdin_closes_at_the_result_of_a_turn_without_steers() {
    let mut turn = turn();
    turn.signals
        .send(TurnSignal::Replayed("the prompt".to_owned()))
        .unwrap();
    turn.signals.send(TurnSignal::Result).unwrap();
    assert!(turn.stdin.next().await.is_none());
}

#[tokio::test]
async fn a_sent_steer_keeps_stdin_open_until_the_turn_that_showed_it_has_ended() {
    let mut turn = turn();
    turn.messages.send("<steer>go</steer>".to_owned()).unwrap();
    assert_eq!(text(&turn.stdin.next().await.unwrap()), "<steer>go</steer>");
    // The turn in progress ended before Claude Code took the queued message: it starts another.
    turn.signals.send(TurnSignal::Result).unwrap();
    turn.signals
        .send(TurnSignal::Replayed("<steer>go</steer>".to_owned()))
        .unwrap();
    assert!(turn.stdin.next().now_or_never().is_none());
    turn.signals.send(TurnSignal::Result).unwrap();
    assert!(turn.stdin.next().await.is_none());
}

#[tokio::test]
async fn a_steer_waiting_when_a_result_arrives_is_written_before_stdin_closes() {
    // Both are ready before stdin is asked for its next message, many times over: whichever
    // order they are looked at in must not decide whether the steer is written.
    for _ in 0..64 {
        let mut turn = turn();
        turn.signals.send(TurnSignal::Result).unwrap();
        turn.messages.send("<steer>go</steer>".to_owned()).unwrap();
        assert_eq!(text(&turn.stdin.next().await.unwrap()), "<steer>go</steer>");
        // The steer starts a turn of its own; stdin stays open until that turn has ended.
        assert!(turn.stdin.next().now_or_never().is_none());
        turn.signals
            .send(TurnSignal::Replayed("<steer>go</steer>".to_owned()))
            .unwrap();
        turn.signals.send(TurnSignal::Result).unwrap();
        assert!(turn.stdin.next().await.is_none());
    }
}

#[tokio::test]
async fn stdin_closes_when_stdout_has_ended() {
    let mut turn = turn();
    turn.messages.send("<steer>go</steer>".to_owned()).unwrap();
    assert!(turn.stdin.next().await.is_some());
    drop(turn.signals);
    assert!(turn.stdin.next().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn stdin_closes_when_a_sent_steer_stays_unreported_after_a_result() {
    let mut turn = turn();
    turn.messages.send("<steer>go</steer>".to_owned()).unwrap();
    assert!(turn.stdin.next().await.is_some());
    turn.signals.send(TurnSignal::Result).unwrap();
    let started = tokio::time::Instant::now();
    assert!(turn.stdin.next().await.is_none());
    assert_eq!(started.elapsed(), super::UNREPORTED_AFTER_RESULT);
}

#[tokio::test]
async fn a_message_reported_without_its_text_is_the_oldest_one_sent() {
    let mut turn = turn();
    turn.messages.send("first".to_owned()).unwrap();
    turn.messages.send("second".to_owned()).unwrap();
    assert_eq!(text(&turn.stdin.next().await.unwrap()), "first");
    assert_eq!(text(&turn.stdin.next().await.unwrap()), "second");
    // Each queued message starts a turn of its own; stdin stays open until the last has ended.
    for _ in 0..2 {
        turn.signals.send(TurnSignal::Result).unwrap();
        turn.signals.send(TurnSignal::Taken).unwrap();
        assert!(turn.stdin.next().now_or_never().is_none());
    }
    // A report with nothing left unreported, such as the prompt's own, changes nothing.
    turn.signals.send(TurnSignal::Taken).unwrap();
    turn.signals.send(TurnSignal::Result).unwrap();
    assert!(turn.stdin.next().await.is_none());
}

#[tokio::test]
async fn messages_stop_when_their_source_is_retired_and_the_result_still_closes_stdin() {
    let mut turn = turn();
    drop(turn.messages);
    turn.signals.send(TurnSignal::Result).unwrap();
    assert!(turn.stdin.next().await.is_none());
}
