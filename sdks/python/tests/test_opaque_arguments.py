from __future__ import annotations

import asyncio
from pathlib import Path

import pytest
from conftest import read_invocations

from zeroshot import Client, GraphSpec, HostedTarget, RunRequest, UniformRuntime


@pytest.mark.parametrize("key", [None, "ordinary-key", "-opaque=é key", ""])
@pytest.mark.parametrize("exact", [False, True])
def test_submission_key_survives_preflight_and_submission(
    fake_native: Path, key: str | None, exact: bool
) -> None:
    async def exercise() -> None:
        runtime = UniformRuntime(harness="codex", provider="openai", model="fixture-model")
        async with Client(target=HostedTarget("platform"), runtime=runtime) as client:
            if exact:
                await client.submit(
                    RunRequest(
                        title="Opaque key",
                        graph=GraphSpec.from_dict({"profile": "openengine.graph.full/v1"}),
                        initial_input={},
                        runtime=runtime,
                        submission_key=key,
                        requests="invoker",
                        workspace=True,
                    )
                )
            elif key is None:
                await client.submit("child", requests="invoker", workspace=True)
            else:
                await client.submit("child", submission_key=key, requests="invoker", workspace=True)

    asyncio.run(exercise())
    calls = [entry["args"] for entry in read_invocations(fake_native)]
    assert len(calls) == 2
    assert "--validate-only" in calls[0]
    assert "--detach" in calls[1]
    keys = []
    for args in calls:
        assert "--requests=invoker" in args
        assert "--workspace" in args
        keys.append(
            next(
                arg.removeprefix("--submission-key=")
                for arg in args
                if arg.startswith("--submission-key=")
            )
        )
    assert keys[0] == keys[1]
    if key is None:
        assert keys[0].startswith("python-")
    else:
        assert keys[0] == key


@pytest.mark.parametrize("after", [None, "ordinary-cursor", "-opaque=é cursor", ""])
def test_inbox_cursor_preserves_omission_and_bytes(fake_native: Path, after: str | None) -> None:
    async def exercise() -> None:
        async with Client(target=HostedTarget("platform")) as client:
            if after is None:
                await client.inbox()
            else:
                await client.inbox(after=after)

    asyncio.run(exercise())
    [call] = read_invocations(fake_native)
    expected = ["inbox", "list", "--limit", "50"]
    if after is not None:
        expected.append(f"--after={after}")
    assert call["args"] == [*expected, "--target", "platform"]
