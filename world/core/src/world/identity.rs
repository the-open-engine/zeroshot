//! Resolution within an explicitly authorized view. Labels never participate.
pub use zeroshot_world_contract::identity::{ResolvedLink, merge_views, read_views};
#[cfg(test)]
use super::schema::*;
#[cfg(test)]
mod conflicts_tests;
#[cfg(test)]
mod tests;
