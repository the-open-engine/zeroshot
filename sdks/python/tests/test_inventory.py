"""Inventory pagination keeps the tuple API and the original cursorless projection."""

from __future__ import annotations

import asyncio
from collections.abc import Callable
from pathlib import Path

import pytest

from zeroshot import Client, HostedTarget, ProtocolError, TargetError
from zeroshot._process import NativeProcess


def entry(run_id: str) -> dict:
    return {
        "runId": run_id,
        "title": "Queued",
        "size": "medium",
        "atCursor": "cloud:1",
        "status": {"phase": "queued"},
    }


def inventory_client(
    monkeypatch: pytest.MonkeyPatch, response: Callable[[int], dict]
) -> tuple[Client, list[list[str]]]:
    calls: list[list[str]] = []

    async def read(_self: NativeProcess, arguments: list[str]) -> dict:
        calls.append(arguments)
        return response(len(calls) - 1)

    monkeypatch.setattr(NativeProcess, "json", read)
    return Client(target=HostedTarget("platform")), calls


def test_inventory_aggregates_pages_on_the_same_target(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    pages = [
        {"runs": [entry("new"), entry("tie")], "nextCursor": "opaque_1-Z"},
        {"runs": [entry("old")]},
    ]
    client, calls = inventory_client(monkeypatch, pages.__getitem__)
    result = asyncio.run(client.list_runs())
    assert tuple(item.run_id for item in result) == ("new", "tie", "old")
    assert calls == [
        ["list", "--target", "platform"],
        ["list", "--target", "platform", "--cursor", "opaque_1-Z"],
    ]


@pytest.mark.parametrize(
    "pages",
    [
        [{"runs": [entry("same"), entry("same")], "nextCursor": "a"}],
        [{"runs": [entry("same")], "nextCursor": "a"}, {"runs": [entry("same")]}],
        [{"runs": [entry("a")], "nextCursor": "a"}, {"runs": [entry("b")], "nextCursor": "a"}],
        [
            {"runs": [entry("a")], "nextCursor": "a"},
            {"runs": [entry("b")], "nextCursor": "b"},
            {"runs": [entry("c")], "nextCursor": "a"},
        ],
        [{"runs": [], "nextCursor": "a"}],
        [{"runs": [entry("a")], "nextCursor": ""}],
        [{"runs": [entry("a")], "nextCursor": "padded="}],
        [{"runs": [entry("a")], "nextCursor": "é"}],
        [{"runs": [entry("a")], "nextCursor": "x" * 513}],
        [{"runs": [entry("a")], "nextCursor": None}],
        [{"runs": [entry("a")], "nextCursor": "a"}, {"other": []}],
        [{"runs": [entry(str(i)) for i in range(51)], "nextCursor": "a"}],
    ],
)
def test_inventory_refuses_invalid_pagination_without_partial_results(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch, pages: list[dict]
) -> None:
    client, _calls = inventory_client(monkeypatch, pages.__getitem__)
    with pytest.raises(ProtocolError):
        asyncio.run(client.list_runs())


@pytest.mark.parametrize("count", [10_000, 10_001])
def test_inventory_entry_ceiling_applies_only_after_pagination_is_established(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch, count: int
) -> None:
    def response(index: int) -> dict:
        end = min((index + 1) * 50, count)
        page = {"runs": [entry(str(i)) for i in range(index * 50, end)]}
        if end < count:
            page["nextCursor"] = f"page_{index + 1}"
        return page

    client, calls = inventory_client(monkeypatch, response)
    if count == 10_000:
        assert len(asyncio.run(client.list_runs())) == count
    else:
        with pytest.raises(ProtocolError, match="entry limit"):
            asyncio.run(client.list_runs())
    assert len(calls) == (count + 49) // 50


@pytest.mark.parametrize("exhausted", [False, True])
def test_inventory_request_ceiling_stops_before_request_1025(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch, exhausted: bool
) -> None:
    def response(index: int) -> dict:
        page = {"runs": [entry(str(index))]}
        if index < 1023 or not exhausted:
            page["nextCursor"] = f"page_{index + 1}"
        return page

    client, calls = inventory_client(monkeypatch, response)
    if exhausted:
        assert len(asyncio.run(client.list_runs())) == 1024
    else:
        with pytest.raises(ProtocolError, match="1,024 requests"):
            asyncio.run(client.list_runs())
    assert len(calls) == 1024


def test_inventory_cursorless_first_response_preserves_large_duplicate_inventory(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    client, calls = inventory_client(monkeypatch, lambda _: {"runs": [entry("same")] * 10_001})
    assert len(asyncio.run(client.list_runs())) == 10_001
    assert len(calls) == 1


def test_inventory_continuation_failure_propagates_without_partial_results(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    def response(index: int) -> dict:
        if index:
            raise TargetError("stale cursor")
        return {"runs": [entry("first")], "nextCursor": "a"}

    client, calls = inventory_client(monkeypatch, response)
    with pytest.raises(TargetError, match="stale cursor"):
        asyncio.run(client.list_runs())
    assert len(calls) == 2
