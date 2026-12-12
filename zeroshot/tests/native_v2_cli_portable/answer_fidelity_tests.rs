//! Finite numbers survive actual CLI, controller, SQLite and SDK process boundaries.
use super::{Fixture, success};

#[test]
fn numeric_answers_retain_exact_values_and_retry_after_process_restart() {
    let fixture = Fixture::new();
    success(
        &fixture
            .sdk_command(include_str!("answer_fidelity.py"))
            .arg(fixture.root.path(""))
            .output()
            .unwrap(),
    );
}
