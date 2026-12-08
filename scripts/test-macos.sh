#!/usr/bin/env bash
set -euxo pipefail

# Run from the repository root after building the embedded UI and installing pinned Restic.

# Offline schema discovery and command help
cargo test --locked --package zeroshot --features ui --test native_v2_schema --test native_v2_cli_help

# Parallel terminals
cargo test --locked --package zeroshot --features ui --test full_v1_reducer --test full_v1_reducer_boundaries
cargo test --locked --package zeroshot --features ui --lib -- \
  parallel_branch_terminals_cancel_and_drain_siblings_before_finishing \
  built_in_templates_have_no_terminals_inside_parallel_branches \
  parallel_terminal_ui_fixture_matches_canonical_control_replay

# Provider transcripts
cargo test --locked --package zeroshot --lib --features ui -- \
  native_v2_claude::transcript::tests \
  native_v2_codex::output::tests \
  native_v2_pi::transcript::tests

# Context repositories and environment
cargo test --locked --package zeroshot --lib --features ui -- \
  native_v2_admission::tests::context native_v2_admission::tests::workspaces caller_git_config context_git_trust context_path_is_reserved
cargo test --locked --package zeroshot --lib --features ui -- \
  active_memory::
cargo test --locked --package zeroshot --features ui --test native_v2_foreground_failure_cause \
  memory_diagnostics::postmortem_provider_without_answer_reports_redacted_cause_and_one_summary -- --exact
cargo test --locked --package openengine-cluster-protocol --test native_v2_run --test native_v2_observation
cargo test --locked --package openengine-cluster-protocol --lib native_v2_run::environment::tests

# Recovery history and retained workspaces. Hosted capsule allocation requires Linux, so the
# hosted allocator's retained-workspace tests run only there.
cargo test --locked --package zeroshot --features ui --test native_v2_cli_portable -- \
  failed_loop_rewinds_across_handoffs_and_restarts_at_the_original_entry \
  request_suspension_rewinds_to_checkpoint_and_root_with_current_files \
  interrupted_serial_answers_retry_without_losing_history_or_workspace \
  earlier_version_checkpoints_stay_listed_and_each_refusal_names_the_restart \
  inbox_default_selects_a_surviving_answer_after_rewind_discards_a_later_question
cargo test --locked --package zeroshot --features ui --lib -- \
  cross_execution_rewind_keeps_the_exact_prefix_and_invalidates_open_history \
  logical_vector_pages_seek_the_owning_range_and_reject_discarded_ids \
  canonical_history_checks_definitions_and_pages_before_forwarding \
  canonical_history_reports_a_malformed_reconnect_page_as_an_error \
  logical_watch_usage \
  retained_checkpoint_resolution_restores_from_an_owner_without_a_current_catalog \
  unavailable_legacy_rewind_does_not_hide_other_runs

# Ledger storage failures
cargo test --locked --package zeroshot --lib --features ui -- \
  v2_run_ledger::sqlite::storage_failure_tests \
  native_v2_platform::tests::runtime_failure

# Process provenance
cargo test --locked --package zeroshot --lib --features ui -- execution::process::authority

# Forge network and access
cargo test --locked --package zeroshot --lib --features ui -- \
  native_v2_cli::tests::review_tests::forge:: \
  native_v2_cli::execution::submission::review_input::tests \
  issue_tracker::tests native_v2_admission::issue_number::tests \
  native_v2_delivery::adapter::input::tests \
  source_code_provider::adapters::core::network::tests \
  source_code_provider::adapters::core::github::access::tests \
  source_code_provider::adapters::core::github::api::tests \
  source_code_provider::adapters::core::gitlab::tests::network_tests \
  native_v2_local::token_file::tests::caller_network_snapshot \
  native_v2_delivery::command::tests \
  native_v2_delivery::transport_http::tests \
  native_v2_delivery::tests::transport_matrix

# Controller sockets and APFS workspace clones
ZEROSHOT_REQUIRE_APFS_CLONE=1 cargo test --locked --package zeroshot --lib --features ui -- \
  native_v2_portable_controller::transport::unix::tests \
  native_v2_supervisor::checkpoints::filesystem::tests::macos_ \
  native_v2_supervisor::checkpoints::filesystem::tests::cancellation_after_metadata_leaves_only_the_prior_snapshot

# Target files, including early authentication and framing refusals
cargo test --locked --package openengine-cluster-protocol --test target_files
cargo test --locked --package zeroshot --features ui --lib -- \
  native_v2_files::tests native_v2_target_authority::tests::files \
  native_v2_target_authority::tests::requests \
  native_v2_supervisor::checkpoints::tests::git_checkpoints_restore_mutable_inputs_without_staging_them \
  native_v2_supervisor::checkpoints::tests::unborn_git_checkpoint_restores_without_a_stop_receiver \
  execution::platform::tests::private_state_round_trips_and_replaces_an_existing_file
cargo test --locked --package zeroshot --features ui --bin zeroshot -- \
  native_v2_target::serve::tests::direct_serve_surfaces_hosting_preparation_failures --exact
cargo test --locked --package zeroshot --features ui --test native_v2_files

# Workspace export
cargo test --locked --package zeroshot --features ui --test native_v2_export_workspace
cargo test --locked --package zeroshot --features ui --lib native_v2_cli::execution::export_workspace::tests

# Unhandled worker errors
cargo test --locked --package zeroshot --features ui --test full_v1_reducer -- unhandled:: trace::unchecked
cargo test --locked --package zeroshot --features ui --test native_v2_cli_portable \
  unchecked_worker_error_fails_foreground_status_and_logs
cargo test --locked --package zeroshot --features ui --test native_v2_cli_local \
  fixture::steering::steer_selected_older_checkpoint_inherits_only_receipts_in_saved_conversation
cargo test --locked --package zeroshot --features ui --lib -- \
  native_v2_cli::templates::tests::unhandled native_v2_supervisor::tests::failure_logs v2_run_ledger::tests::failure_context

# Admission and node input sizes
cargo test --locked --package zeroshot --lib --features ui -- \
  input_sizes input_size submission_size oversized_submission admitted_run_size node_input_size
cargo test --locked --package zeroshot --features ui --test native_v2_cli_portable -- \
  oversized_submissions oversized_node_input

# Checkpoint forge access, discard, diagnostics and capture logs
cargo test --locked --package zeroshot --features ui --test native_v2_local_delivery_gh_search_path \
  checkpoint_resume_checks_the_restored_certificate_once_before_agents_start
cargo test --locked --package zeroshot --lib --features ui -- \
  native_v2_cli::local::backend::discard_tests workspace_discard_rejects_redirected_roots interrupted_delivery_rechecks
cargo test --locked --package zeroshot --features ui --test native_v2_cli_portable discard_workspace_tests
cargo test --locked --package zeroshot --lib --features ui -- \
  native_v2_supervisor::checkpoints::restic::tests native_v2_supervisor::tests::checkpoint_tests
cargo test --locked --package zeroshot --features ui --test native_v2_cli_local fixture::restic_diagnostics

# Controller shutdown and tool activity
cargo test --locked --package zeroshot --features ui --test native_v2_cli_portable unix_controller
cargo test --locked --package zeroshot --features ui --test native_v2_cli_portable tool_activity
cargo test --locked --package zeroshot --features ui --lib -- \
  native_v2_portable_controller::process::shutdown_tests \
  managed_cleanup_distinguishes_explicit_stop_from_recoverable_shutdown

# Read-only controller inspection and local startup
cargo test --locked --package zeroshot --features ui --lib -- \
  native_v2_capsule::provider_process::environment::tests \
  native_v2_portable_controller::availability::tests native_v2_portable_controller::lease::tests \
  native_v2_cli::local::inspection::tests v2_run_ledger::sqlite::readonly::tests
cargo test --locked --package zeroshot --features ui --test native_v2_cli_portable inspection
cargo test --locked --package zeroshot --lib --features ui native_v2_cli::local::
cargo test --locked --package zeroshot --features ui --test native_v2_cli_portable startup::
cargo test --locked --package zeroshot --features ui --lib -- \
  native_v2_supervisor::tests::suspension_tests:: native_v2_portable_controller::tests::bootstrap_

# Profile state and preflight definition snapshots
cargo test --locked --package zeroshot --features ui --lib -- \
  native_v2_cli::profiles::tests \
  native_v2_cli::tests::management_tests::profile_set_reuses_preflight_definitions_after_files_disappear \
  native_v2_cli::tests::resume_runtime_tests::resume_runtime_dispatches_both_forms_with_only_fresh_replacement_credentials
cargo test --locked --package zeroshot --features ui --bin zeroshot native_v2_target::tests::management

# Resume checkpoint policy and network authority
cargo test --locked --package zeroshot --lib --features ui native_v2_cli::execution::resume_due::tests
cargo test --locked --package zeroshot --lib --features ui \
  mapped_waits_keep_absolute_deadlines_and_completed_siblings_across_successors
cargo test --locked --package zeroshot --lib --features ui -- \
  native_v2_target_authority::tests::resume_refusals native_v2_target_authority::tests::checkpoint_opt_out
cargo test --locked --package zeroshot --features ui --test native_v2_cli_local \
  networks_cleared_agent_labels_cannot_use_human_cli_or_rpc_across_runs

# Explicit request/final publications and filepath response correction
cargo test --locked --package zeroshot --features ui --lib -- \
  native_v2_supervisor::tests::artifacts native_v2_codex::tests::filepath \
  native_v2_platform::tests::cleanup v2_run_ledger::sqlite::readonly::tests::timing \
  native_v2_runner::response native_v2_request::tests \
  native_v2_cli::execution::request_tests native_v2_cli::oecp::tests::file_answer_tests \
  native_v2_observability::tests::publications \
  profile_ui::runs::tests::status::request_attachments profile_ui::tests::file_workflows \
  native_v2_admission::tests::requests::artifact \
  native_v2_admission::profile_expansion::wire_contract::profile_linking \
  profile_ui::tests::profile_results native_v2_supervisor::tests::checkpoint_seed::
cargo test --locked --package openengine-cluster-server --test graph_verifier_boundaries profile_calls::
cargo test --locked --package openengine-cluster-protocol --test payload_subtyping --test canonical

# Launch-name snapshots and compatible remote history
cargo test --locked --package zeroshot --lib --features ui -- \
  launch_names native_v2_cli::execution::submission::profiles::
cargo test --locked --package zeroshot --bin zeroshot --features ui -- launch_names

# Hosted recovery v2 is fixture-backed; it does not depend on deployed Platform support.
cargo test --locked --package zeroshot --features ui --bin zeroshot recovery_v2
cargo test --locked --package zeroshot --features ui --lib -- \
  native_v2_observability::history::timeline::tests \
  native_v2_observability::tests::replay::logical_subscriptions_replay_only_surviving_ranges_and_drain_suspended_predecessors \
  native_v2_cli::tests::checkpoint_tests::sdk_observed_head_guard_remains_for_local_and_named_direct_recovery
cargo test --locked --package zeroshot --features ui --test native_v2_hosted_recovery
cargo test --locked --package openengine-cluster-protocol --lib native_v2_hosted::recovery::tests

# Trusted issue effects, including portable fixture HTTP and durable repeat records.
cargo test --locked --package zeroshot --lib --features ui -- \
  native_v2_issue_delivery:: native_v2_admission::tests::issues \
  source_code_provider::adapters::issues::tests::github_issue_api_routes_cloud_and_prefixed_server_instances \
  source_code_provider::adapters::core::tests::prefixed_github_instances_bind_to_the_selected_repository \
  native_v2_supervisor::tests::delivery_gate::issue_after_git_delivery_preserves_the_last_workspace_writer_receipt \
  native_v2_target_authority::tests::target_without_issue_records_refuses_before_allocating_a_controller
