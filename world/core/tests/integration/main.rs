//! Every `zeroshot-world-core` integration suite, linked into one test binary.
//!
//! Each suite was its own binary, and linking 14 copies of the library dominated the CI test job.
//! Suites stay separate modules, so a filter such as `cargo test --test integration timeline_tests`
//! still selects one. Tests that re-run themselves in a child process must name their full
//! module path: see `common::test_path` and `common::assert_ran_one`.
#![allow(clippy::unwrap_used, clippy::expect_used)] // Fixture helpers outside #[test] fns.

mod common;
#[path = "../../src/repo/fixtures/git.rs"]
mod git_fixture;

mod connections_tests;
mod external_agents_tests;
mod harness_descriptor_tests;
mod loc_settlement_tests;
mod relations_tests;
mod timeline_tests;
mod village_tests;
mod workspace_identity_tests;
mod world_config_tests;
mod world_server_tests;
