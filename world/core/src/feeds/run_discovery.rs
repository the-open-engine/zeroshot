//! Run discovery health: did `zeroshot list` answer, and can this CLI export admitted graphs?
use crate::host::{CmdResult, Host, fmt_iso_secs, run_strings};
use crate::world::schema::{RunDiscovery, RunDiscoveryReason as Reason, RunDiscoveryState as State};
use serde_json::Value;
use time::OffsetDateTime;

/// The capability probe prints help text and reads no runs.
const PROBE_TIMEOUT: u64 = 10;

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The list answered (possibly with zero runs) and `history --definition` exists.
    Ready,
    /// The list answered, but the CLI predates `history --definition`, so live runs cannot be
    /// attributed to a graph profile.
    Incompatible,
    Failed(Reason),
}

/// One listing attempt. Runs are kept when the CLI is incompatible: they are real activity,
/// only their graph attribution is unknown.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub runs: Option<Vec<Value>>,
    pub outcome: Outcome,
}

fn failure(done: &CmdResult) -> Option<Reason> {
    if done.spawn_failed() {
        Some(Reason::SpawnFailed)
    } else if done.timed_out() {
        Some(Reason::Timeout)
    } else {
        (!done.ok()).then_some(Reason::ExitFailed)
    }
}

/// Only an explicit `{"runs": [...]}` of run objects proves the list. `{}`, an error object
/// such as `{"error": "offline"}`, or a malformed row is unreadable, never an empty list.
fn parse_runs(out: &str) -> Option<Vec<Value>> {
    let data: Value = serde_json::from_str(out).ok()?;
    let object = data.as_object()?;
    if object.contains_key("error") {
        return None;
    }
    let runs = object.get("runs")?.as_array()?;
    runs.iter()
        .all(|run| run["runId"].as_str().is_some_and(|id| !id.is_empty()))
        .then(|| runs.clone())
}

pub(crate) fn discover(host: &dyn Host, timeout: u64) -> Listing {
    let failed = |reason| Listing {
        runs: None,
        outcome: Outcome::Failed(reason),
    };
    let done = host.run(&run_strings(&["zeroshot", "list"]), None, timeout, None);
    if let Some(reason) = failure(&done) {
        return failed(reason);
    }
    let Some(runs) = parse_runs(&done.out) else {
        return failed(Reason::BadOutput);
    };
    let probe = host.run(
        &run_strings(&["zeroshot", "history", "--help"]),
        None,
        PROBE_TIMEOUT,
        None,
    );
    let outcome = match failure(&probe) {
        Some(reason @ (Reason::SpawnFailed | Reason::Timeout)) => return failed(reason),
        _ if probe.ok() && probe.out.contains("--definition") => Outcome::Ready,
        // An older CLI rejects `history` or does not list `--definition`.
        _ => Outcome::Incompatible,
    };
    Listing {
        runs: Some(runs),
        outcome,
    }
}

pub(crate) fn health(outcome: Outcome, wall: OffsetDateTime) -> RunDiscovery {
    let (state, reason) = match outcome {
        Outcome::Incompatible => (State::Incompatible, Some(Reason::DefinitionMissing)),
        Outcome::Failed(reason) => (State::Unavailable, Some(reason)),
        Outcome::Ready => (State::Ready, None),
    };
    RunDiscovery {
        state,
        reason,
        since: Some(fmt_iso_secs(wall)),
        ..RunDiscovery::default()
    }
}

#[cfg(test)]
mod tests;
