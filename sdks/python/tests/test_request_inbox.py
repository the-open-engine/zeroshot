from __future__ import annotations

import asyncio
from pathlib import Path

import pytest
from conftest import read_invocations

from zeroshot import Client, HostedTarget, InvalidRequestError, LocalTarget, UniformRuntime
from zeroshot._projection import _suspension
from zeroshot.errors import ProtocolError


@pytest.mark.parametrize("requests", [None, "invoker"])
def test_requests_reaches_cli_preflight_and_submission(
    requests: str | None, fake_native: Path
) -> None:
    async def exercise() -> None:
        async with Client(
            target=HostedTarget("platform"),
            runtime=UniformRuntime(harness="codex", provider="openai", model="caller-model"),
        ) as client:
            if requests is None:
                await client.submit("child")
            else:
                await client.submit("child", requests="invoker")

    asyncio.run(exercise())
    runs = [item["args"] for item in read_invocations(fake_native) if item["args"][0] == "run"]
    assert len(runs) == 2
    for arguments in runs:
        assert ("--requests=invoker" in arguments) == (requests == "invoker")


def test_requests_refuses_local_target_before_native_launch(fake_native: Path) -> None:
    async def exercise() -> None:
        async with Client(
            target=LocalTarget(),
            runtime=UniformRuntime(harness="codex", provider="openai", model="caller-model"),
        ) as client:
            with pytest.raises(InvalidRequestError):
                await client.submit("child", requests="invoker")

    asyncio.run(exercise())
    assert read_invocations(fake_native) == []


def test_inbox_suspension_preserves_original_hold_without_a_human_question() -> None:
    inbox = {
        "occurrenceId": "occurrence-one",
        "fromRunId": "child",
        "warmUntil": 2000,
        "dueAt": 3000,
    }
    value = {
        "reason": "inbox",
        "node": "receive",
        "createdAt": 1000,
        "inbox": inbox,
    }
    status = _suspension(value, "suspended")
    assert status["reason"] == "inbox"
    assert status["due_at"] == 3000
    assert status["inbox_wait"] == inbox
    assert status["request"] is None
    with pytest.raises(ProtocolError):
        _suspension({**value, "wait": {"dueAt": 3000}}, "suspended")
    with pytest.raises(ProtocolError):
        _suspension({**value, "reason": "wait"}, "suspended")
