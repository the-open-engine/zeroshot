//! A process-wide fake for an isolated test process, including commands from background threads.
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

static FAKE: OnceLock<fn(&[String])> = OnceLock::new();
static CALLS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn forbid_subprocesses() {
    FAKE.set(|command| panic!("Snapshot mode spawned {command:?}"))
        .unwrap();
}

pub(super) fn check(command: &[String]) {
    if let Some(fake) = FAKE.get() {
        CALLS.fetch_add(1, Ordering::SeqCst);
        fake(command);
    }
}

pub(crate) fn assert_unused() {
    assert_eq!(
        CALLS.load(Ordering::SeqCst),
        0,
        "a background spawn was attempted"
    );
}
