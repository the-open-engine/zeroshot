"""V5 keeps named answer receipts and public handles independent of worker identities."""

from __future__ import annotations

import asyncio
import dataclasses
import inspect
import json
from pathlib import Path

import pytest

from zeroshot import AnsweredBy, Client, ProtocolError
from zeroshot._projection import _inbox_request
from zeroshot.client import Run


def receipt(output: object) -> dict[str, object]:
    return {
        "runId": "original-run",
        "node": "approval",
        "createdAt": 1000,
        "request": {
            "id": "question",
            "text": "Approve?",
            "signals": {},
            "output": {"kind": "record", "fields": {}},
            "expiresAt": 2000,
        },
        "state": "answered",
        "answer": {"signals": {}, "output": output},
        "answeredBy": {"kind": "person", "displayName": "Alex Rivera"},
        "answeredAt": 1500,
    }


@pytest.mark.parametrize(
    "output",
    [
        False,
        None,
        {},
        [],
        "",
        9007199254740993,
        {"nested": [False, None, {}, [], {"partId": "authored value"}]},
    ],
)
def test_named_receipt_preserves_json_and_answer_time_identity(output: object) -> None:
    value = receipt(output)
    detail = _inbox_request(json.loads(json.dumps(value)))
    assert detail.answer == value["answer"]
    assert detail.answered_by == AnsweredBy(kind="person", display_name="Alex Rivera")
    assert detail.answered_at == 1500
    assert not hasattr(detail, "part_id")
    assert not hasattr(detail, "successor_part_id")


@pytest.mark.parametrize("kind", ["run", "person", "service", "future"])
def test_answerer_identity_is_scoped_to_its_kind(kind: str) -> None:
    value = receipt(False)
    actor = {"kind": kind, "displayName": "Review", "id": "supervisor"}
    value["answeredBy"] = actor
    assert _inbox_request(value).answered_by == AnsweredBy(
        kind=kind, display_name="Review", id="supervisor"
    )
    if kind == "run":
        del actor["id"]
        with pytest.raises(ProtocolError, match="answerer identity"):
            _inbox_request(value)


@pytest.mark.parametrize("field", ["answer", "answeredBy"])
def test_v5_answered_receipts_cannot_silently_drop_winner_facts(field: str) -> None:
    value = receipt(False)
    del value[field]
    with pytest.raises(ProtocolError, match="accepted answer receipt"):
        _inbox_request(value)


def test_legacy_file_receipt_explicitly_marks_the_original_answer_unavailable() -> None:
    value = receipt(False)
    del value["answer"]
    del value["answeredAt"]
    value["answeredBy"] = {"kind": "unknown", "displayName": "Answerer unknown"}
    value["answerUnavailable"] = True
    detail = _inbox_request(value)
    assert detail.state == "answered"
    assert detail.answer is None
    assert detail.answer_unavailable
    assert detail.answered_by == AnsweredBy(kind="unknown", display_name="Answerer unknown")
    assert detail.answered_at is None
    for invalid in (
        {"answerUnavailable": False},
        {"answerUnavailable": "true"},
        {"answer": {"signals": {}, "output": "/private/hydrated/path"}},
        {"answeredBy": {"kind": "person", "displayName": "Alex Rivera"}},
        {"state": "pending"},
    ):
        with pytest.raises(ProtocolError):
            _inbox_request({**value, **invalid})


@pytest.mark.parametrize("state", ["pending", "stopped", "expired"])
def test_unanswered_questions_cannot_acquire_an_actor(state: str) -> None:
    value = receipt(False)
    value["state"] = state
    with pytest.raises(ProtocolError, match="unanswered"):
        _inbox_request(value)
    for field in ("answer", "answeredBy", "answeredAt"):
        del value[field]
    assert _inbox_request(value).answered_by is None


def test_public_run_api_has_no_physical_selectors() -> None:
    for method in (Client.get_run, Run.__init__, Run.answer, Run.resume):
        assert "part_id" not in inspect.signature(method).parameters
    assert not {"_part_id", "_observed_part_id"}.intersection(Run.__slots__)
    assert "request_id" in inspect.signature(Run.answer).parameters
    assert dataclasses.is_dataclass(AnsweredBy)


def test_answer_keeps_original_handle_and_refuses_foreign_receipt(
    fake_native: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    async def scenario() -> None:
        async with Client() as client:
            run = client.get_run("original-run")
            monkeypatch.setenv("FAKE_RECEIPT", json.dumps({"runId": "original-run"}))

            # Inject the native reply and exercise the SDK method,
            # including its input-file serialization.
            class Native:
                async def json(self, arguments: list[str]) -> object:
                    assert "--part" not in arguments and "--api-observed-part" not in arguments
                    assert arguments[arguments.index("--request-id") + 1] == "question"
                    payload = json.loads(
                        Path(arguments[arguments.index("--input") + 1]).read_text()
                    )
                    assert payload == {"signals": {}, "output": False}
                    return {"runId": reported[0]}

            reported = ["original-run"]
            monkeypatch.setattr(client, "_native", lambda **_: Native())
            assert await run.answer({"signals": {}, "output": False}, request_id="question") is run
            reported[0] = "foreign-run"
            with pytest.raises(ProtocolError, match="different run"):
                await run.answer({"signals": {}, "output": False}, request_id="question")
            assert run.id == "original-run"

    asyncio.run(scenario())


@pytest.mark.parametrize(
    "replacement", [None, False, {}, {"signals": {}}, {"signals": [], "output": False}]
)
def test_v5_rejects_malformed_answer_receipts(replacement: object) -> None:
    value = receipt(False)
    value["answer"] = replacement
    with pytest.raises(ProtocolError):
        _inbox_request(value)


@pytest.mark.parametrize("field", ["answeredBy", "answeredAt"])
def test_named_actors_require_their_acceptance_receipt(field: str) -> None:
    value = receipt(False)
    value[field] = None
    with pytest.raises(ProtocolError, match="accepted answer receipt"):
        _inbox_request(value)


@pytest.mark.parametrize("method", ["status", "suspend", "force_stop", "vectors", "vector"])
@pytest.mark.parametrize("foreign", [False, True])
def test_scoped_sidecar_results_require_the_original_run(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch, method: str, foreign: bool
) -> None:
    if foreign:
        monkeypatch.setenv("FAKE_ALIAS", "original-run")

    async def scenario() -> None:
        async with Client() as client:
            run = client.get_run("original-run")
            operation = getattr(run, method)
            arguments = ["vector-1"] if method == "vector" else []
            if foreign:
                with pytest.raises(ProtocolError, match="different run"):
                    await operation(*arguments)
            else:
                assert (await operation(*arguments)).run_id == run.id
            assert run.id == "original-run"

    asyncio.run(scenario())


@pytest.mark.parametrize("method", ["vectors", "vector"])
def test_vector_members_require_the_original_run(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch, method: str
) -> None:
    monkeypatch.setenv("FAKE_VECTOR_RUN_ID", "foreign-run")

    async def scenario() -> None:
        async with Client() as client:
            run = client.get_run("original-run")
            with pytest.raises(ProtocolError, match="different run"):
                if method == "vector":
                    await run.vector("vector-1")
                else:
                    await run.vectors()

    asyncio.run(scenario())


def test_named_vector_requires_the_requested_id(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_VECTOR_ID", "another-vector")

    async def scenario() -> None:
        async with Client() as client:
            with pytest.raises(ProtocolError, match="different vector"):
                await client.get_run("original-run").vector("vector-1")

    asyncio.run(scenario())
