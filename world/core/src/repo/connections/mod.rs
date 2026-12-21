//! Language-independent evidence, deliberately separate from cross-repository relations.
mod changes;
mod coupling;
#[cfg_attr(not(unix), path = "imports/unavailable.rs")]
pub(crate) mod imports;
mod keys;
mod reference;
mod rollup;
mod scan;

pub use coupling::{Commit, scores};
pub use reference::ReferenceIndex;
pub use rollup::{divergence, rollup};
pub use scan::snapshot;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Edge {
    pub source: String,
    pub target: String,
    pub channel: String,
    pub score: f64,
    pub support: usize,
}
impl Edge {
    fn reference(source: &str, target: &str) -> Self {
        Self {
            source: source.into(),
            target: target.into(),
            channel: "reference".into(),
            score: 1.0,
            support: 1,
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connections {
    pub at: i64,
    pub edges: Vec<Edge>,
    pub rollups: Vec<Edge>,
    pub commits: Vec<Commit>,
}
#[cfg(test)]
mod tests;
