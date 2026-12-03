from __future__ import annotations

import asyncio
import re
from pathlib import Path

import pytest
from conftest import read_invocations

from zeroshot import Client, HostedTarget, InboxRequest

REPOSITORY_ROOT = Path(__file__).parents[3]
PYTHON_FENCE = re.compile(r"^```python\n(.*?)^```$", re.MULTILINE | re.DOTALL)
DOCUMENTS = (
    REPOSITORY_ROOT / "docs" / "guides" / "python-sdk.md",
    REPOSITORY_ROOT / "sdks" / "python" / "README.md",
)


@pytest.mark.parametrize("document", DOCUMENTS, ids=lambda path: path.name)
def test_documented_python_snippets_compile(document: Path) -> None:
    snippets = PYTHON_FENCE.findall(document.read_text(encoding="utf-8"))

    assert snippets
    for number, snippet in enumerate(snippets, start=1):
        compile(snippet, f"{document}:python block {number}", "exec")


@pytest.mark.parametrize("document", DOCUMENTS, ids=lambda path: path.name)
def test_documented_answers_use_sdk_request_identity(
    document: Path, fake_native: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    text = document.read_text(encoding="utf-8")
    if document.name == "python-sdk.md":
        snippet = next(
            block for block in PYTHON_FENCE.findall(text) if "async def approve(" in block
        )
    else:
        expression = re.search(r"`(await run.answer\(answer, request_id=[^`]+\))`", text)
        assert expression is not None
        snippet = f"async def approve(run, question):\n    return {expression[1]}\n"

    answer = {"signals": {"decision": "approved"}, "output": {"feedback": ""}}
    namespace = {"answer": answer}
    exec(compile(snippet, str(document), "exec"), namespace)

    async def exercise() -> None:
        async with Client(target=HostedTarget("platform")) as client:
            run = client.get_run("original")
            question = await run.request()
            assert isinstance(question, InboxRequest)
            assert question.request.id == "question"
            monkeypatch.setenv("FAKE_HEAD_PART", "new-head")
            continued = await namespace["approve"](run, question)
            assert continued.id == run.id
            assert continued.current_part_id == "successor"

    asyncio.run(exercise())
    calls = read_invocations(fake_native)
    assert calls[0]["args"] == ["inbox", "show", "original", "--target", "platform"]
    assert len(calls) == 2
    assert calls[1]["args"][:4] == ["answer", "original", "--request-id", "question"]
    assert "--part" not in calls[1]["args"]
    assert calls[1]["--input"] == answer
