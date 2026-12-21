"""Accepted finite doubles must survive every read, and identical retries stay successful."""

import asyncio
import json
import math
import os
import random
import sqlite3
import struct
import subprocess
import sys
from pathlib import Path

from zeroshot import Client, LocalTarget, SubmissionConflictError

root = Path(sys.argv[1])
binary = os.environ["ZEROSHOT_PYTHON_NATIVE_BINARY"]
text = {
    "kind": "record",
    "fields": {"text": {"required": True, "type": {"kind": "string"}}},
}
graph = {
    "profile": "openengine.graph.full/v1",
    "initialInput": text,
    "policy": {"policy": "policy.native-v2@1", "default": "deny"},
    "root": {
        "kind": "seq",
        "name": "root",
        "state": text,
        "promotedStatePaths": [],
        "children": [
            {
                "kind": "verifier",
                "name": "ask",
                "worker": "builtin.request.ask@1",
                "input": text,
                "output": {
                    "kind": "record",
                    "fields": {
                        "values": {
                            "required": True,
                            "type": {"kind": "array", "items": {"kind": "number"}},
                        }
                    },
                },
                "signals": {},
                "diagnostic": {
                    "kind": "record",
                    "fields": {
                        "message": {"required": True, "type": {"kind": "string"}}
                    },
                },
                "attempts": 1,
                "inputBindings": [
                    {"target": ["text"], "value": {"source": "state", "path": ["text"]}}
                ],
                "writeBindings": [],
            },
            {
                "kind": "succeed",
                "name": "done",
                "output": {"kind": "null"},
                "bindings": [],
            },
        ],
    },
}
runtime = {
    "harness": "codex",
    "provider": "openai",
    "workspaceCheckpoints": True,
    "activeMemory": {"repository": False, "graph": False},
    "globalAgents": {"postmortem": {"enabled": False}},
    "nodes": {"ask": {"kind": "request"}},
}
# Two independently reproduced failures, plus deterministic normal/subnormal/exponent coverage.
numbers = [
    -126548.53998828307,
    -7.717782539261933e-215,
    -0.0,
    sys.float_info.max,
    sys.float_info.min,
    math.ulp(0.0),
]
rng = random.Random(739451)
while len(numbers) < 512:
    value = struct.unpack("!d", rng.getrandbits(64).to_bytes(8, "big"))[0]
    if math.isfinite(value):
        numbers.append(value)
answer = {"signals": {}, "output": {"values": numbers}}
for name, value in [
    ("graph", graph),
    ("runtime", runtime),
    ("input", {"text": "Numbers?"}),
    ("answer", answer),
]:
    (root / (name + ".json")).write_text(json.dumps(value, allow_nan=False))


def command(*args):
    policy = ["--controller", "contained"] if args[0] in ("run", "answer") else []
    result = subprocess.run([binary, args[0], *policy, *args[1:]], capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    return result


def exact(answer):
    values = answer["output"]["values"]
    actual = [float(value).hex() for value in values]
    expected = [value.hex() for value in numbers]
    assert actual == expected, [(a, b) for a, b in zip(actual, expected) if a != b][:3]


async def exercise():
    receipt = json.loads(
        command(
            "run",
            "--title",
            "Finite number fidelity",
            "--graph",
            str(root / "graph.json"),
            "--input",
            str(root / "input.json"),
            "--runtime-config",
            str(root / "runtime.json"),
            "--detach",
        ).stdout
    )
    run_id = receipt["runId"]
    async with Client(target=LocalTarget(controller="contained")) as client:
        run = client.get_run(run_id)
        for _ in range(600):
            status = await run.status()
            if status.request is not None:
                question = status.request.id
                break
            await asyncio.sleep(0.05)
        else:
            raise AssertionError("Question not issued")
        assert await run.answer(answer, request_id=question) is run
        await run.wait(wait_timeout=60)
        detail = await run.request(request_id=question)
        exact(detail.answer)
        actor, accepted_at = detail.answered_by, detail.answered_at
    before = set((root / "state/runs").iterdir())
    # Reopen the Python client and native reader processes, and retry the identical file bytes.
    async with Client(target=LocalTarget(controller="contained")) as client:
        run = client.get_run(run_id)
        assert await run.answer(answer, request_id=question) is run
        assert (
            json.loads(
                command(
                    "answer",
                    run_id,
                    "--request-id",
                    question,
                    "--input",
                    str(root / "answer.json"),
                ).stdout
            )
            == receipt
        )
        for index, replacement in [(0, math.nextafter(numbers[0], math.inf)), (2, 0.0)]:
            changed_values = [*numbers]
            changed_values[index] = replacement
            changed = {"signals": {}, "output": {"values": changed_values}}
            try:
                await run.answer(changed, request_id=question)
            except SubmissionConflictError:
                pass
            else:
                raise AssertionError(
                    f"A different finite value at {index} must conflict"
                )
        detail = await run.request(request_id=question)
        exact(detail.answer)
        assert (detail.answered_by, detail.answered_at) == (actor, accepted_at)
    assert set((root / "state/runs").iterdir()) == before
    answers, cursor = [], None
    for _ in range(10):
        page = json.loads(
            command("history", run_id, *(["--after", cursor] if cursor else [])).stdout
        )
        answers.extend(
            entry["event"]["vector"]["answer"]
            for entry in page["events"]
            if entry["event"].get("vector", {}).get("kind") == "answer"
        )
        if page["complete"]:
            break
        cursor = page["nextCursor"]
    assert len(answers) == 1
    exact(answers[0])
    # Inspect the committed JSON independently of native projection/number decoding.
    stored = []
    for ledger in (root / "state/runs").glob("*/runs.sqlite3"):
        with sqlite3.connect(f"file:{ledger.as_posix()}?mode=ro", uri=True) as db:
            for (payload,) in db.execute("SELECT event_json FROM v2_run_events"):
                event = json.loads(payload)
                vector = event.get("vector", {})
                if vector.get("kind") == "answer":
                    stored.append(vector["answer"])
    assert len(stored) == 1
    exact(stored[0])


asyncio.run(exercise())
