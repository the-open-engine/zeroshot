//! Dark-factory v1 JSON CLI client, zeroshot log parser, and run archives.
use serde_json::Value;

pub mod dark_factory;
pub(crate) mod run_details;
pub mod run_discovery;
mod run_target;
pub use run_target::RunTarget;
pub mod zeroshot_logs;

pub use dark_factory::{
    DEFAULT_CATEGORY_KEYS, FactorySpec, LaneSpec, category, claimed_operation_ids, find_binary,
    read_jsonl, snapshot_factories, spec_from_json,
};
pub use run_discovery::{Listing, Outcome as DiscoveryOutcome};
pub use zeroshot_logs::{action_from_record, activity, stream_logs};

/// List runs on a target and check that the CLI can attribute them to graph profiles.
pub fn discover_runs(host: &dyn crate::host::Host, target: &RunTarget) -> Listing {
    run_discovery::discover(&target.on(host), 60)
}

pub(crate) fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
