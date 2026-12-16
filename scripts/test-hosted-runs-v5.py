"""Run provider-free shared v5 release checks on each supported native OS."""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import subprocess
import sys

ZEROSHOT_PACKAGE_DIR = Path(__file__).resolve().parent.parent / "zeroshot"


def check_test_output(command: list[str], stdout: str) -> None:
    counts = re.findall(r"test result: ok\. (\d+) passed", stdout)
    if not counts or sum(map(int, counts)) == 0:
        raise RuntimeError(f"No regressions selected: {command}")


def run(*arguments: str) -> None:
    command = ["cargo", "test", "--locked", *arguments]
    result = subprocess.run(
        command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT
    )
    print(result.stdout, end="", flush=True)
    result.check_returncode()
    check_test_output(command, result.stdout)


def build_test_executable(*arguments: str) -> str:
    command = [
        "cargo",
        "test",
        "--locked",
        "--no-run",
        "--message-format=json",
        *arguments,
    ]
    result = subprocess.run(
        command, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )
    if result.stderr:
        print(result.stderr, end="", flush=True)
    result.check_returncode()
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


run("-p", "openengine-cluster-protocol")
run(
    "-p",
    "openengine-cluster-client",
    "-p",
    "openengine-cluster-server",
    "-p",
    "openengine-cluster-testkit",
)

zeroshot_lib_tests = build_test_executable("-p", "zeroshot", "--features", "ui", "--lib")
for selection in (
    "active_memory::postmortem::tests::initialization::one_public_history_keeps_distinct_completion_positions_from_both_owners",
    "active_memory::postmortem::tests::scoped_maintenance::all_postmortem_roles_preserve_public_environment_and_private_ownership",
    "native_v2_platform::tests::runtime_failure::",
    "native_v2_cli::execution::request_tests::",
    "native_v2_cli::execution::incomplete_stream_tests::",
    "native_v2_cli::execution::failure_tests::",
    "native_v2_cli::execution::resume_due::tests::",
    "native_v2_cli::local::local_contract_tests::stream_tests::",
    "native_v2_cli::local::backend::discard_tests::",
    "native_v2_cli::local::backend::tests::logical_vector_pages_seek_the_owning_range_and_reject_discarded_ids",
    "native_v2_cli::oecp::tests::",
    "native_v2_cli::tests::checkpoint_tests::",
    "native_v2_observability::history::contract::tests::canonical_projections::",
    "native_v2_observability::lineage::tests::",
    "native_v2_observability::history::timeline::tests::",
    "native_v2_observability::tests::replay::",
    "native_v2_request::tests::",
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
):
    run_compiled(zeroshot_lib_tests, selection, "--test-threads=2")

zeroshot_bin_tests = build_test_executable(
    "-p", "zeroshot", "--features", "ui", "--bin", "zeroshot"
)
for selection in (
    "native_v2_target::controller_authority::hosted_runs::stream_tests::",
    "native_v2_target::tests::hosted_authority::runtime_lanes::recovery::hosted_inbox_details_are_bound_to_the_requested_run_and_question",
    "native_v2_target::tests::contracts::runtime_recovery_",
    "native_v2_target::tests::integration::resume_runtime_tests::",
    "native_v2_target::tests::integration::lost_runtime_ack_tests::",
):
    run_compiled(zeroshot_bin_tests, selection)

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
# Hosted allocation transfers workspace ownership on Linux; receipt-only checks above are portable.
if sys.platform == "linux":
    run_compiled(
        zeroshot_lib_tests,
        "native_v2_hosting::tests::checkout::workspace_storage::external_storage_restores_attested_receipt_separately_from_worker_file_value",
        "--exact",
    )
if os.name != "nt":
    run("-p", "zeroshot", "--features", "ui", "--test", "local_workspaces_chaos", "--test", "native_v2_acp", "--", "--test-threads=2")
    run_compiled(
        zeroshot_lib_tests,
        "native_v2_cli::local::inspection::tests::",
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
