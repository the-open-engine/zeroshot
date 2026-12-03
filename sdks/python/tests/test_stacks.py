"""Hosted stack value-model tests."""

import pytest

from zeroshot import StackDelivery, StackRequest, StackRun, StackWaitTimeout


def test_stack_run_defensively_copies_authored_input() -> None:
    authored_input = {"task": {"labels": ["initial"]}}

    run = StackRun(input=authored_input)
    authored_input["task"]["labels"].append("mutated")

    assert run.to_dict() == {"input": {"task": {"labels": ["initial"]}}}


@pytest.mark.parametrize("delivery", ["merge", "stacked_pull_requests"])
def test_stack_request_manifest_carries_the_delivery_mode(delivery: StackDelivery) -> None:
    request = StackRequest(
        title="Release",
        repository="owner/repo",
        branch="main",
        profile="org:software-change",
        delivery=delivery,
        expires_at="2026-09-11T00:00:00Z",
        runs={"build": StackRun(input={"task": "build"})},
    )

    manifest = request.to_dict()

    assert manifest["schema"] == "zeroshot.stack/v1"
    assert manifest["delivery"] == delivery


def test_stack_wait_timeout_carries_the_durable_handle() -> None:
    class Handle:
        id = "stack-1"

    handle = Handle()
    error = StackWaitTimeout(handle, 1.5)

    assert error.stack is handle
    assert error.wait_timeout == 1.5
    assert str(error) == "stack stack-1 did not finish within 1.5 seconds"


def test_stack_run_preserves_environment_overrides() -> None:
    # No environment means the run inherits the shared definition.
    inherited = StackRun(input={"task": "build"})
    assert "environment" not in inherited.to_dict()

    # An explicit empty environment must not be omitted.
    base = StackRun(input={"task": "build"}, environment={})
    assert base.to_dict()["environment"] == {}

    # A populated override must survive serialization.
    authored_environment = {
        "variables": {"CI": "true"}
    }

    custom = StackRun(
        input={"task": "build"},
        environment=authored_environment,
    )

    authored_environment["variables"]["CI"] = "changed"

    assert custom.to_dict()["environment"] == {
        "variables": {"CI": "true"}
    }

    # Mutating the serialized result must not affect the model.
    serialized = custom.to_dict()
    serialized["environment"]["variables"]["CI"] = "modified"

    assert custom.to_dict()["environment"] == {
        "variables": {"CI": "true"}
    }


def test_stack_request_preserves_shared_and_per_run_environments() -> None:
    shared_environment = {
        "variables": {"SHARED": "true"}
    }

    request = StackRequest(
        title="Release",
        repository="owner/repo",
        branch="main",
        profile="org:software-change",
        delivery="merge",
        expires_at="2026-12-01T00:00:00Z",
        environment=shared_environment,
        runs={
            "inherited": StackRun(input={"task": "one"}),
            "base": StackRun(
                input={"task": "two"},
                environment={},
            ),
            "custom": StackRun(
                input={"task": "three"},
                environment={"variables": {"CI": "true"}},
            ),
        },
    )

    manifest = request.to_dict()

    assert manifest["environment"] == {
        "variables": {"SHARED": "true"}
    }

    assert "environment" not in manifest["runs"]["inherited"]

    assert manifest["runs"]["base"]["environment"] == {}

    assert manifest["runs"]["custom"]["environment"] == {
        "variables": {"CI": "true"}
    }

    # Verify that the original dictionary was defensively copied.
    shared_environment["variables"]["SHARED"] = "changed"

    assert request.to_dict()["environment"] == {
        "variables": {"SHARED": "true"}
    }

    # Verify that serialization returns independent data.
    manifest["environment"]["variables"]["SHARED"] = "modified"

    assert request.to_dict()["environment"] == {
        "variables": {"SHARED": "true"}
    }
