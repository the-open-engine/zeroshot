"""SDK resume defaults and native endpoint identity."""

from __future__ import annotations

import asyncio
from pathlib import Path

import pytest
from conftest import read_invocations

from zeroshot import Client, DirectTarget, HostedTarget, InvalidRequestError, LocalTarget


@pytest.mark.parametrize("absolute", [True, False])
def test_local_state_directory_preserves_native_endpoint_spelling(
    absolute: bool,
    fake_native: Path,
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.chdir(tmp_path)
    selected = Path("state") / ".." / "state"
    expected = Path.cwd() / selected
    target = LocalTarget(state_dir=expected if absolute else selected)

    async def exercise() -> None:
        async with Client(target=target) as client:
            await client.get_run("failed-run").resume()

    asyncio.run(exercise())
    invocations = read_invocations(fake_native)
    assert any(item["args"][0] == "resume" for item in invocations)
    assert all(item["stateDir"] == str(expected) for item in invocations)


@pytest.mark.parametrize("target_kind", ["local", "contained", "direct", "hosted"])
def test_resume_uses_native_selection_without_inspecting_status(
    target_kind: str, fake_native: Path
) -> None:
    async def scenario() -> None:
        target = {
            "local": LocalTarget(),
            "contained": LocalTarget(controller="contained"),
            "direct": DirectTarget("https://target.example"),
            "hosted": HostedTarget("prod"),
        }[target_kind]
        async with Client(target=target) as client:
            resumed = await client.get_run("original").resume()
            assert resumed.id == "original" and resumed.current_part_id == "successor"

    asyncio.run(scenario())
    calls = [entry["args"] for entry in read_invocations(fake_native)]
    assert not any(args[0] == "status" for args in calls)
    resume = next(args for args in calls if args[0] == "resume")
    assert "--restart" not in resume


def test_request_id_selects_the_same_question_for_inspection_and_answer(
    fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("FAKE_INBOX_REQUEST_ID", "question-2")

    async def exercise() -> None:
        async with Client() as client:
            run = client.get_run("original")
            page = await client.inbox()
            request_id = page.requests[0].request_id
            assert request_id == "question-2"
            await run.request(request_id=request_id)
            monkeypatch.setenv("FAKE_HEAD_PART", "successor")
            pinned = client.get_run("original", part_id="original")
            with pytest.raises(InvalidRequestError, match="no longer current"):
                await pinned.answer({"signals": {}, "output": {}}, request_id=request_id)
            with pytest.raises(InvalidRequestError, match="no longer current"):
                await run.answer(
                    {"signals": {}, "output": {}}, request_id=request_id, part_id="original"
                )
            await run.answer(
                {"signals": {"decision": "approved"}, "output": {}}, request_id=request_id
            )

    asyncio.run(exercise())
    for call in read_invocations(fake_native):
        args = call["args"]
        if args[:2] != ["inbox", "list"]:
            assert args[args.index("--request-id") + 1] == "question-2"


def test_named_recovery_carries_observed_guard_separately_from_explicit_pins(
    fake_native: Path,
) -> None:
    async def exercise() -> None:
        async with Client(target=HostedTarget("prod")) as client:
            run = client.get_run("original")
            await run.status()
            await run.resume(operation_key="replay")
            await run.resume(from_checkpoint="C1", operation_key="rewind")
            await run.resume(
                restart=True,
                discard_workspace_changes=True,
                operation_key="restart",
                part_id="original",
            )
            with pytest.raises(ValueError, match="conflict"):
                await run.resume(restart=True, from_checkpoint="C1")

    asyncio.run(exercise())
    calls = [entry["args"] for entry in read_invocations(fake_native)]
    resumes = [args for args in calls if args[0] == "resume"]
    assert len(resumes) == 3
    assert "--part" not in resumes[0] and "--part" not in resumes[1]
    for args in resumes[:2]:
        assert args[args.index("--api-observed-part") + 1] == "original"
    assert "--api-observed-part" not in resumes[2]
    assert resumes[0][-2:] == ["--operation-key", "replay"]
    assert resumes[1][-4:] == ["--from-checkpoint", "C1", "--operation-key", "rewind"]
    assert "--restart" in resumes[2]
    assert "--discard-workspace-changes" in resumes[2]
    assert resumes[2][resumes[2].index("--part") + 1] == "original"


@pytest.mark.parametrize(
    "target", [HostedTarget("platform"), HostedTarget("vm")], ids=["hosted-v1", "named-direct"]
)
def test_named_serial_answer_preserves_observed_question_guard(
    target: HostedTarget, fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    async def exercise() -> None:
        async with Client(target=target) as client:
            run = client.get_run("original")
            await run.request()
            monkeypatch.setenv("FAKE_HEAD_PART", "question-two")
            with pytest.raises(InvalidRequestError, match="no longer current"):
                await run.answer({"signals": {"decision": "approved"}, "output": {}})
            # Only an addressed question can follow its owner across a handoff.
            await run.answer(
                {"signals": {"decision": "approved"}, "output": {}}, request_id="question-one"
            )

    asyncio.run(exercise())
    answers = [
        entry["args"] for entry in read_invocations(fake_native) if entry["args"][0] == "answer"
    ]
    assert answers[0][answers[0].index("--part") + 1] == "original"
    assert "--part" not in answers[1]
