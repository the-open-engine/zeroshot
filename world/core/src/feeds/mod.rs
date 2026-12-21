//! Provider-agnostic Factory Feed v1 interface, zeroshot log parser, and run archives.
use serde_json::Value;

pub mod factory_feed;
pub(crate) mod run_details;
pub mod run_discovery;
mod run_feed;
mod run_target;
#[cfg(test)]
pub(crate) use run_feed::public_run_id;
pub(crate) use run_feed::{RunListings, factory_references};
pub use run_feed::{CliRunFeed, RunFeed, RunFeedSet, RunContribution, MAX_OBSERVATIONS_PER_RUN};
pub use run_target::RunTarget;
pub mod zeroshot_logs;

pub use factory_feed::{
    FACTORY_FEED_ENV, FACTORY_FEED_VERSION, FactoryBinding, FactoryFeed, FactoryFeedEntry,
    FactoryFeedPayload, FactoryFeedSet, FactoryFeedSource, LaneBinding, claimed_operation_ids,
};
pub use run_details::profiles::project_graph_profile;
pub use run_discovery::{Listing, Outcome as DiscoveryOutcome};
pub use zeroshot_logs::{action_from_record, activity, stream_logs};

/// List runs on a target and check that the CLI can attribute them to graph profiles.
pub fn discover_runs(host: &dyn crate::host::Host, target: &RunTarget) -> Listing {
    run_discovery::discover(&target.on(host), 60)
}

pub(crate) fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
