"""Run provider-free shared v5 release checks on each supported native OS."""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import time

ZEROSHOT_PACKAGE_DIR = Path(__file__).resolve().parent.parent / "zeroshot"

SUITES = ("all", "cluster-and-lib", "integration-portable", "integration-local")

ZEROSHOT_LIB_SELECTIONS = (
    "native_v2_runner::response::tests::review_responses::",
    "native_v2_runner::tests::profile_identity::",
    "execution::process::tests::coverage_contract_hosted_identity_boundaries_fail_closed_without_launching_processes",
    "native_v2_request::inbox::tests::",
    "native_v2_admission::tests::inbox::",
    "native_v2_admission::profile_expansion::wire_contract::inbox_",
    "native_v2_supervisor::tests::inbox_tests::",
    "native_v2_cli::tests::parser_tests::inbox_",
    "profile_ui::tests::static_assets_and_bootstrap_are_native_and_self_contained",
    "profile_ui::tests::selected_wait_workers_connect_validate_and_save_each_fixed_input",
    "active_memory::tests::export_tests::",
    "active_memory::store::export::tests::",
    "native_v2_target_authority::tests::memory_export::",
    "native_v2_cli::execution::submission::named_source::tests::memory_export_",
    "native_v2_codex::",
    "native_v2_pi::",
    "harnesses::adapters::core::antigravity::conversation::tests::",
    "native_v2_runner::conversations::tests::",
    "native_v2_supervisor::tests::provider_quotas::",
    "native_v2_supervisor::checkpoints::filesystem::tests::checkpoint_git_reconstructs_administration_missing_from_staging",
    "active_memory::postmortem::tests::initialization::one_public_history_keeps_distinct_completion_positions_from_both_owners",
    "active_memory::postmortem::tests::scoped_maintenance::all_postmortem_roles_preserve_public_environment_and_private_ownership",
    "native_v2_platform::tests::runtime_failure::",
    "native_v2_local::workspace::tests::",
    "native_v2_cli::execution::request_tests::",
    "native_v2_cli::execution::incomplete_stream_tests::",
    "native_v2_cli::execution::failure_tests::",
    "native_v2_cli::execution::resume_due::tests::",
    "native_v2_cli::local::inspection::tests::request_tests::force_uses_the_first_connection_without_a_status_read_or_reconnect",
    "native_v2_portable_controller::availability::tests::",
    "native_v2_portable_controller::tests::token_file_bootstrap_keeps_credentials_out_of_submission_and_consumes_private_path",
    "native_v2_cli::local::local_contract_tests::stream_tests::",
    "native_v2_cli::local::backend::discard_tests::",
    "native_v2_cli::local::backend::tests::pagination_",
    "native_v2_cli::local::backend::tests::logical_vector_pages_seek_the_owning_range_and_reject_discarded_ids",
    "native_v2_cli::oecp::tests::",
    "native_v2_cli::update::tests::",
    "native_v2_target_authority::tests::history::",
    "native_v2_target_authority::tests::http_fixture::",
    "native_v2_cli::tests::checkpoint_tests::",
    "native_v2_cli::tests::parser_tests::hosted_list_",
    "native_v2_observability::history::contract::tests::canonical_projections::",
    "native_v2_observability::lineage::tests::",
    "native_v2_observability::history::timeline::tests::",
    "native_v2_observability::tests::replay::",
    "native_v2_request::tests::",
    "native_v2_admission::tests::requests::",
    "native_v2_supervisor::tests::artifacts::",
    "workspace::data::tests::request_inputs_",
    "native_v2_hosting::workspaces::tests::",
    "native_v2_hosting::authority_tests::",
    "native_v2_platform::tests::suspension_tests::",
    "native_v2_platform::tests::cases_3::trusted_bootstrap_preserves_original_identity_and_author_facing_input",
    "native_v2_files::tests::publications::",
    "native_v2_target_authority::tests::files::cleanup::",
    "v2_run_ledger::tests::sqlite_reopens_legacy_generic_and_absent_source_without_fabricated_provenance",
    "v2_run_ledger::tests::legacy_answers::",
    "profile_ui::runs::tests::",
    "native_v2_target_authority::tests::requests::",
    "native_v2_target_authority::tests::resume_refusals::",
    "native_v2_target_authority::tests::obsolete_http_write_refuses_a_stalled_body_before_controller_or_submission",
)

NAMED_TARGET_SELECTIONS = (
    "native_v2_target::tests::hosted_authority::runtime_lanes::log_selection_",
    "native_v2_target::tests::hosted_authority::machine::explicit_endpoint_",
    "native_v2_target::tests::hosted_authority::lost_submission_reply::explicit_submission_",
    "native_v2_target::tests::hosted_authority::runtime_lanes::recovery::inbox_",
    "native_v2_target::tests::contracts::inbox_",
    "native_v2_target::tests::hosted_authority::memory_export::",
    "native_v2_target::controller_authority::hosted_runs::stream_tests::",
    "native_v2_target::tests::hosted_authority::pagination::",
    "native_v2_target::controller_authority::hosted_runs::list_tests::",
    "native_v2_target::tests::hosted_authority::runtime_lanes::recovery::hosted_inbox_details_are_bound_to_the_requested_run_and_question",
    "native_v2_target::tests::contracts::runtime_recovery_",
    "native_v2_target::tests::integration::resume_runtime_tests::",
    "native_v2_target::tests::integration::lost_runtime_ack_tests::",
)

TIMINGS: list[tuple[float, str]] = []


def check_test_output(command: list[str], stdout: str) -> None:
    counts = re.findall(r"test result: ok\. (\d+) passed", stdout)
    if not counts or sum(map(int, counts)) == 0:
        raise RuntimeError(f"No regressions selected: {command}")


def run(*arguments: str) -> None:
    command = ["cargo", "test", "--locked", *arguments]
    started = time.monotonic()
    try:
        result = subprocess.run(
            command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT
        )
        print(result.stdout, end="", flush=True)
        result.check_returncode()
        check_test_output(command, result.stdout)
    finally:
        TIMINGS.append((time.monotonic() - started, " ".join(arguments)))


def build_test_executable(*arguments: str) -> str:
    command = [
        "cargo",
        "test",
        "--locked",
        "--no-run",
        "--message-format=json",
        *arguments,
    ]
    started = time.monotonic()
    try:
        result = subprocess.run(
            command, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE
        )
        if result.stderr:
            print(result.stderr, end="", flush=True)
        result.check_returncode()
    finally:
        TIMINGS.append((time.monotonic() - started, f"compile {' '.join(arguments)}"))
    executables = []
    for line in result.stdout.splitlines():
        if not line.startswith("{"):
            continue
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact" and message.get(
            "profile", {}
        ).get("test"):
            executable = message.get("executable")
            if executable:
                executables.append(executable)
    if len(executables) != 1:
        raise RuntimeError(
            f"Expected 1 test executable for {command}, found {executables}"
        )
    return executables[0]


def run_compiled(executable: str, *arguments: str) -> None:
    command = [executable, *arguments]
    started = time.monotonic()
    try:
        result = subprocess.run(
            command,
            cwd=ZEROSHOT_PACKAGE_DIR,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
        )
        print(result.stdout, end="", flush=True)
        result.check_returncode()
        check_test_output(command, result.stdout)
    finally:
        TIMINGS.append(
            (time.monotonic() - started, arguments[0] if arguments else executable)
        )


def run_cluster_and_lib() -> None:
    # The viewer consumes the same public reducer fixture as the native timeline tests.
    ui = ZEROSHOT_PACKAGE_DIR.parent / "ui"
    subprocess.run(
        [
            "node",
            str(ui / "node_modules/tsx/dist/cli.mjs"),
            "--test",
            str(ui / "src/loop-rounds.test.ts"),
        ],
        cwd=ui.parent,
        check=True,
    )
    run("-p", "openengine-cluster-protocol")
    run(
        "-p",
        "openengine-cluster-client",
        "-p",
        "openengine-cluster-server",
        "-p",
        "openengine-cluster-testkit",
    )

    zeroshot_lib_tests = build_test_executable(
        "-p", "zeroshot", "--features", "ui", "--lib"
    )
    for selection in ZEROSHOT_LIB_SELECTIONS:
        run_compiled(zeroshot_lib_tests, selection, "--test-threads=2")
    if os.name != "nt":
        # Allocation tests are Linux-gated; portable hosting checks still run on macOS.
        for selection in (
            "native_v2_hosting::tests::",
            "native_v2_delivery::tests::queue_conflict::",
            "native_v2_delivery::tests::conversations::feedback_filter::",
            "source_code_provider::adapters::core::github::feedback::tests::",
            "native_v2_local::token_file::tests::delivery_validator_capture_removes_the_control_and_selects_a_fresh_private_executable",
            "native_v2_cli::local::inspection::tests::",
            "native_v2_claude::tests::failure::",
            "source_code_provider::adapters::core::github::target::tests::",
            "native_v2_hosting::repository::tests::",
            "native_v2_cli::local::local_contract_tests::",
            "native_v2_delivery::transport::chaos_tests::cancelled_git_",
        ):
            run_compiled(zeroshot_lib_tests, selection, "--test-threads=2")

    for selection in NAMED_TARGET_SELECTIONS:
        run_compiled(zeroshot_lib_tests, selection)


def run_integration_portable() -> None:
    run(
        "-p",
        "zeroshot",
        "--features",
        "ui",
        "--test",
        "fault_contract",
        "--test",
        "native_v2_cli_portable",
        "--test",
        "native_v2_cli_help",
        "--test",
        "native_v2_hosted_recovery",
        "--test",
        "native_v2_trusted_host",
        "--test",
        "native_v2_export_workspace",
        "--test",
        "native_v2_files",
        "--",
        "--test-threads=2",
    )


def run_integration_local() -> None:
    if os.name == "nt":
        raise RuntimeError(
            "The integration-local suite is Unix-only and must not be scheduled on Windows."
        )
    run(
        "-p",
        "zeroshot",
        "--features",
        "ui",
        "--test",
        "local_workspaces_chaos",
        "--test",
        "native_v2_acp",
        "--test",
        "streaming_process_runner",
        "--",
        "--test-threads=2",
    )
    run(
        "-p",
        "zeroshot",
        "--features",
        "ui",
        "--test",
        "native_v2_cli_local",
        "--",
        "--test-threads=2",
    )


def print_timing_summary(suite: str, total_seconds: float) -> None:
    if not TIMINGS:
        return
    print(
        f"\n=== Hosted Runs v5 timing summary ({suite}, total {total_seconds:.1f}s) ===",
        flush=True,
    )
    for elapsed, label in sorted(TIMINGS, key=lambda item: item[0], reverse=True)[:15]:
        print(f"  {elapsed:6.1f}s  {label}", flush=True)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Run provider-free shared v5 release checks on native OSes."
    )
    parser.add_argument(
        "--suite",
        choices=SUITES,
        default="all",
        help="Subset of v5 checks to execute (default: all).",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> None:
    args = parse_args(argv)
    started = time.monotonic()
    try:
        if args.suite in ("all", "cluster-and-lib"):
            run_cluster_and_lib()
        if args.suite in ("all", "integration-portable"):
            run_integration_portable()
        if args.suite == "integration-local" or (
            args.suite == "all" and os.name != "nt"
        ):
            run_integration_local()
    finally:
        print_timing_summary(args.suite, time.monotonic() - started)


if __name__ == "__main__":
    main()
