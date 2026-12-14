//! Git-backed settlements, cross-repository relations.
mod cache;
pub mod checkouts;
pub mod connections;
pub mod git_tools;
pub(crate) mod homebrew;
pub mod loc;
pub mod relations;
pub mod settlement;
pub mod village;

pub use git_tools::{match_folder, repo_root};
pub use relations::discover_relations;
pub use settlement::{current_branch, default_branch, lane_diff, repo_settlement, run_checkpoints};
