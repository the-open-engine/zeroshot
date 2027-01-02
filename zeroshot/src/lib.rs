// The CLI's named-target modules also use the library paths used by external clients.
extern crate self as zeroshot_engine;

mod active_memory;
pub mod execution;
pub mod full_v1_reducer;
pub mod harnesses;
mod http_body;
pub mod issue_tracker;
pub mod native_v2_admission;
pub mod native_v2_candidate;
pub mod native_v2_capsule;
#[path = "harnesses/adapters/core/claude/mod.rs"]
pub mod native_v2_claude;
pub mod native_v2_cli;
#[path = "harnesses/adapters/core/codex/mod.rs"]
pub mod native_v2_codex;
pub mod native_v2_comment_delivery;
pub mod native_v2_contract;
#[path = "harnesses/adapters/core/copilot/mod.rs"]
pub mod native_v2_copilot;
pub mod native_v2_delivery;
pub mod native_v2_hosting;
pub mod native_v2_issue_delivery;
#[cfg(feature = "kubernetes")]
mod native_v2_kubernetes;
pub mod native_v2_local;
pub mod native_v2_observability;
#[path = "harnesses/adapters/core/pi/mod.rs"]
pub mod native_v2_pi;
pub mod native_v2_platform;
pub mod native_v2_portable_controller;
pub mod native_v2_review;
pub mod native_v2_runner;
pub mod native_v2_supervisor;
pub mod native_v2_target_authority;
pub mod product_errors;
mod provider_value;
#[path = "source_code/mod.rs"]
pub mod source_code_provider;
pub mod v2_run_ledger;
pub mod worker_catalog;

pub mod fault;
pub mod observability;

/// Local browser profile editor, served from the native binary.
#[cfg(feature = "ui")]
pub mod profile_ui;

/// Shared native workspace catalog, authoring and validation without browser assets.
#[cfg(feature = "workspace")]
pub mod workspace;

pub mod native_v2_wait;

pub mod native_v2_request;

mod native_v2_runtime_config;

pub mod native_v2_files;

mod script_effects;

pub use native_v2_cli::oecp::target_client;
pub(crate) use native_v2_cli::native_v2_target;
