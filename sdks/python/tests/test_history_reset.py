"""Rewind closes streaming views, while wait reloads authoritative status."""

from __future__ import annotations

import asyncio
import json
from pathlib import Path

import pytest
from conftest import read_invocations

from zeroshot import Client, HistoryResetError
from zeroshot._process import NativeProcess


@pytest.mark.parametrize("secret", ["history_reset", "history.reset", "HISTORY_RESET"])
def test_reset_classification_survives_credentials_equal_to_protocol_fields(
    tmp_path: Path, secret: str
) -> None:
    native = NativeProcess(Path("zeroshot"), cwd=tmp_path, environment={}, secrets=(secret,))
    diagnostic = {
        "schema": "zeroshot.error/v1",
        "kind": "history_reset",
        "code": "history.reset",
        "message": f"reload; secret={secret}",
        "details": {},
        "node": None,
        "path": None,
    }
    error = native._error(b"Reconnecting\n" + json.dumps(diagnostic).encode(), 1)
    assert isinstance(error, HistoryResetError)
    assert str(error) == "reload; secret=<redacted>"


@pytest.mark.parametrize("operation", ["watch", "logs"])
def test_rewind_is_a_typed_reset_after_delivered_events(
    fake_native: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, operation: str
) -> None:
    monkeypatch.setenv("FAKE_HISTORY_RESET", str(tmp_path / "rewound"))

    async def exercise() -> None:
        async with Client() as client:
            run = client.get_run("original")
            stream = run.watch(follow=True) if operation == "watch" else run.logs()
            events = []
            with pytest.raises(HistoryResetError, match="reload without after"):
                async for event in stream:
                    events.append(event)
            assert len(events) == 1
            assert events[0].run_id == run.id

    asyncio.run(exercise())
    assert sum(row["args"][0] == operation for row in read_invocations(fake_native)) == 1


def test_wait_reloads_status_and_never_retries_the_discarded_cursor(
    fake_native: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_HISTORY_RESET", str(tmp_path / "rewound"))

    async def exercise() -> None:
        async with Client() as client:
            result = await client.get_run("original").wait(wait_timeout=5)
            assert result.succeeded and result.run_id == "original"

    asyncio.run(exercise())
    commands = [row["args"] for row in read_invocations(fake_native)]
    assert [command[0] for command in commands] == ["status", "watch", "status", "watch", "status"]
    watches = [command for command in commands if command[0] == "watch"]
    assert [command[command.index("--after") + 1] for command in watches] == [
        "v2:0",
        "fresh-position",
    ]
