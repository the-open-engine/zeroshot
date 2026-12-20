"""Hermetic fake-native fixture for SDK contract tests."""

from __future__ import annotations

import asyncio
import json
import sys
from pathlib import Path
from typing import Any

import pytest

_FAKE_NATIVE = r"""#!/usr/bin/env python3
import json
import locale
import os
import sys
import time

sys.stdout.reconfigure(encoding="utf-8")
if "FAKE_REQUEST_LOCALE" in os.environ:
    locale.setlocale(locale.LC_CTYPE, os.environ["FAKE_REQUEST_LOCALE"])

args = sys.argv[1:]
assert args[:2] == ["--api-contract", "zeroshot.hosted-runs/v6"]
args = args[2:]
log_path = os.environ.get("FAKE_ZEROSHOT_LOG")
handoff = os.environ.get("FAKE_WATCH_HANDOFF")
reset = os.environ.get("FAKE_HISTORY_RESET")
if handoff and os.path.exists(handoff):
    os.environ["FAKE_HEAD_PART"] = "child"

def option(name):
    try:
        return args[args.index(name) + 1]
    except ValueError:
        return None

def request_status():
    text_bytes = os.environ.get("FAKE_REQUEST_STREAM_BYTES")
    status = {"phase":"suspended","reason":"request","node":"approval","createdAt":1000,
            "request":{"id":"question","text":"?" * int(text_bytes) if text_bytes else "Approve?",
                       "signals":{"decision":["approved","rejected"]},
                       "output":{"kind":"record","fields":{}},"expiresAt":2000},"metadata":{}}
    if os.environ.get("FAKE_LARGE_V5_REQUEST"):
        status["request"]["output"]["fields"] = {
            "field" + str(field): {"required": True, "type": {"kind": "enum", "values": [
                f"l{index:04d}" + "a" * 123 for index in range(count)
            ]}} for field, count in enumerate([4096, 4096, 4096, 3694])
        }
    if os.environ.get("FAKE_REQUEST_VALUES"):
        status["request"]["values"] = json.loads(os.environ["FAKE_REQUEST_VALUES"])
    return status

def canonical(run_id):
    return "logical-root" if run_id == os.getenv("FAKE_ALIAS") else run_id

def projection(run_id, status, cursor):
    if os.environ.get("FAKE_REQUEST_STATUS") == "1" and status["phase"] == "admitted":
        status = request_status()
    value = {
        "runId": canonical(run_id),
        "title": "Fake run",
        "source": {
            "repository": "owner/repo",
            "branch": "main",
            "revision": "0" * 40,
        },
        "size": "medium",
        "atCursor": cursor,
        "status": status,
    }
    if os.environ.get("FAKE_LARGE_V5_REQUEST"):
        value["contextSources"] = [
            {"repository": f"owner/project{index}", "branch": "b" * 200, "revision": "0" * 40}
            for index in range(24)
        ]
    return value

def fail(kind, code, message, details):
    print(json.dumps({
        "schema": "zeroshot.error/v1",
        "kind": kind,
        "code": code,
        "message": message,
        "path": None,
        "node": None,
        "details": details,
    }), file=sys.stderr)
    raise SystemExit(1)

def stack_projection(state):
    terminal = state in ("succeeded", "failed", "cancelled", "expired")
    run_state = state if state != "running" else "running"
    return {
        "stackId": "01900000-0000-7000-8000-000000000010",
        "title": "Fake stack",
        "state": state,
        "repository": "owner/repo",
        "branch": "main",
        "submittedAt": "2026-09-10T00:00:00Z",
        "expiresAt": "2026-09-11T00:00:00Z",
        "runs": [{
            "name": "build",
            "runId": "01900000-0000-7000-8000-000000000011",
            "state": run_state,
            "needs": [],
            "sourceBranch": None if state == "queued" else "main",
            "sourceRevision": None if state == "queued" else "0" * 40,
            "readyAt": None if state == "queued" else "2026-09-10T00:01:00Z",
            "queueExpiresAt": "2026-09-11T00:01:00Z",
            "terminalAt": "2026-09-10T00:02:00Z" if terminal else None,
            "waitingReason": "queue_capacity" if state == "queued" else None,
            "errorCode": None,
        }],
    }

failed_status = {
    "phase": "finished",
    "terminalResult": {"status": "failed", "reason": "worker_failed"},
}

entry = {"args": args, "cwd": os.getcwd(), "stateDir": os.environ.get("ZEROSHOT_STATE_DIR")}
if "FAKE_REQUEST_LOCALE" in os.environ:
    entry["locale"] = locale.setlocale(locale.LC_CTYPE)
for name in ("--input", "--graph", "--runtime-config", "--uniform-runtime-config"):
    path = option(name)
    if path:
        with open(path, encoding="utf-8") as stream:
            entry[name] = json.load(stream)
if option("--text-file"):
    with open(option("--text-file"), encoding="utf-8", newline="") as stream:
        entry["text"] = stream.read()
if args[:2] in (["stack", "validate"], ["stack", "submit"]):
    with open(args[2], encoding="utf-8") as stream:
        entry["stack"] = json.load(stream)
if log_path:
    with open(log_path, "a", encoding="utf-8") as stream:
        stream.write(json.dumps(entry) + "\n")

if args == ["--version"]:
    print("zeroshot 0.3.1")
elif args[:2] == ["template", "list"]:
    print(json.dumps(["single-worker", "software-change"]))
elif args[:2] == ["template", "show"]:
    print(json.dumps({
        "profile": "openengine.graph.full/v1",
        "name": args[2],
        "delivery": option("--delivery"),
    }))
elif args[:2] == ["target", "list"]:
    print(os.environ.get("FAKE_TARGET_INVENTORY", json.dumps([
        {"name":"platform", "origin":"https://api.app.zeroshot.sh", "kind":"hosted"},
        {"name":"vm", "origin":"http://127.0.0.1:8080", "kind":"direct"},
    ])))
elif args[:2] == ["target", "remove"]:
    name = args[-1]
    if name == "platform":
        fail("invalid_request", "request.invalid",
             'built-in target "platform" cannot be removed', {})
    if name == "missing":
        fail("invalid_request", "request.invalid", 'target "missing" not found', {})
    print(os.environ.get("FAKE_TARGET_REMOVAL", json.dumps({"name":name, "removed":True})))
elif args[:2] == ["target", "add"] or args[:2] == ["target", "setup"]:
    pass
elif args and args[0] in ("file", "cleanup"):
    if os.getenv("FAKE_FILE_ERROR"):
        fail("invalid_request", os.environ["FAKE_FILE_ERROR"], "file operation refused", {})
    if os.getenv("FAKE_FILE_DELAY"):
        with open(os.environ["FAKE_FILE_PID"], "w") as stream:
            stream.write(str(os.getpid()))
        time.sleep(60)
    address = {"scope":{"kind":"user"},"path":"library/data"}
    responses = {
        "stage":{"kind":"staged","runId":"upload-1","operation":"operation-1"},
        "upload":{"kind":"replaced","address":address,"operation":"operation-1"},
        "list":{"kind":"list","paths":[address]},
        "download":{"output":args[-1]},
        "remove":{"kind":"removed","removed":True},
        "cleanup":{"kind":"cleaned","publications":2,"checkpointLineages":1},
    }
    selected = args[1] if args[0] == "file" else "cleanup"
    result = responses[selected]
    if selected == "list" and "--" in args:
        result = {"kind":"members","selection":{"address":address,"member":""},
                  "entries":[{"kind":"directory","path":""}]}
    print(os.getenv("FAKE_FILE_RESPONSE", json.dumps(result)))
elif args[:2] == ["stack", "validate"]:
    print(json.dumps({"valid": True}))
elif args[:2] == ["stack", "submit"]:
    print(json.dumps(stack_projection("queued")))
elif args[:2] == ["stack", "status"]:
    print(json.dumps(stack_projection("queued")))
elif args[:2] == ["stack", "watch"]:
    print(json.dumps(stack_projection("running")), flush=True)
    if os.environ.get("FAKE_STACK_WATCH_FAIL_BEFORE_TERMINAL") == "1":
        print("zeroshot: stack watch failed before terminal status", file=sys.stderr)
        raise SystemExit(1)
    terminal = os.environ.get("FAKE_STACK_WATCH_TERMINAL", "succeeded")
    print(json.dumps(stack_projection(terminal)), flush=True)
    if terminal != "succeeded" or os.environ.get("FAKE_STACK_WATCH_EXIT_NONZERO") == "1":
        print("zeroshot: stack finished unsuccessfully", file=sys.stderr)
        raise SystemExit(1)
elif args[:2] == ["stack", "force-stop"]:
    print(json.dumps(stack_projection("cancelled")))
elif args and args[0] == "run":
    base = option("--worktree-base")
    if base is not None and base not in ("local", "remote"):
        fail("invalid_request", "request.invalid", "invalid --worktree-base", {})
    if base is not None and "--worktree" not in args:
        fail("invalid_request", "request.invalid", "--worktree-base requires --worktree", {})
    if "--worktree" in args and "--target" in args:
        fail("invalid_request", "request.invalid", "--worktree conflicts with --target", {})
    initial_input = entry.get("--input")
    task = initial_input.get("task") if isinstance(initial_input, dict) else None
    if task == "invalid":
        secret = os.environ.get("OPENROUTER_API_KEY", "")
        print(json.dumps({
            "schema": "zeroshot.error/v1",
            "kind": "invalid_request",
            "code": "runtime.missing_binding",
            "message": (
                "run validation failed: runtime plan has no binding "
                f"for executable node worker; secret={secret}"
            ),
            "path": None,
            "node": "worker",
            "details": {"nativeMessage": f"secret={secret}"},
        }), file=sys.stderr)
        raise SystemExit(1)
    if "--validate-only" in args:
        print(json.dumps({"valid": True}))
    else:
        run_id = "01900000-0000-7000-8000-000000000001"
        print(json.dumps({"runId": run_id}))
elif args and args[0] == "list":
    runs = []
    if os.environ.get("FAKE_LIST_ONE") == "1":
        runs.append(
            projection(
                args[1] if len(args) > 1 else "run-listed",
                {"phase": "admitted"},
                "v2:0",
            )
        )
    print(json.dumps({"runs": runs}, ensure_ascii=False))
elif args and args[0] == "steer":
    if os.environ.get("FAKE_STEER_FAIL"):
        fail("invalid_request", "invalid_request", "run already has successor next", {})
    text = entry["text"]
    print(json.dumps({"runId":canonical(args[1]),
        "steer":{"id":"steer-1","createdAt":1000,
        "textBytes":len(text.encode()),"excerpt":text.encode()[:1024].decode("utf-8", "ignore"),
        "receivedExecutions":0,"executions":[],
        "mode":args[args.index("--mode")+1] if "--mode" in args else "standing"}}))
elif args and args[0] == "suspend":
    status = {"phase":"running","activeExecutions":[],"suspendRequested":True}
    print(json.dumps(projection(args[1], status, "v2:1")))
elif args[:2] in (["inbox", "list"], ["inbox", "show"]):
    request=request_status()["request"]
    request["id"] = option("--request-id") or "question"
    row={"runId":"original","requestId":"question",
         "node":"approval","createdAt":1000,"expiresAt":2000,"state":"pending"}
    if os.getenv("FAKE_INBOX_REQUEST_ID"):
        row["requestId"] = os.environ["FAKE_INBOX_REQUEST_ID"]
    if args[1] == "list": print(json.dumps({"requests":[row],"nextAfter":"original"}))
    else:
        part = option("--part") or os.getenv("FAKE_HEAD_PART") or args[2]
        print(json.dumps({"runId":args[2],
                          "node":"approval","createdAt":1000,
                          "request":request,"state":"pending"}, ensure_ascii=False))
elif args and args[0] in ("answer", "resume"):
    if args[0] == "answer" and os.environ.get("FAKE_ANSWER_FAIL"):
        messages = ["$.output.feedback required", "already has successor next",
                    "request expired; successor next"]
        fail("invalid_request","invalid_request",messages[int(os.environ["FAKE_ANSWER_FAIL"])],{})
    current = os.getenv("FAKE_HEAD_PART") or args[1]
    if option("--part") is not None and option("--part") != current:
        fail("invalid_request","stale_part","selected part is no longer current",{})
    print(json.dumps({"runId":args[1]}))
elif args and args[0] == "vectors":
    root = canonical(args[2] if args[1] == "show" else args[1])
    vector={"id":os.getenv("FAKE_VECTOR_ID", "vector-1"),"kind":"suspend_request",
            "runId":os.getenv("FAKE_VECTOR_RUN_ID", root),"createdAt":1762905600000}
    vectors=[vector]
    if os.environ.get("FAKE_STEER_VECTORS"):
        vector={"id":"steer-1","kind":"steer","runId":root,"createdAt":1762905600000}
        receipt={"id":"receipt-1","kind":"steer_receipt","runId":root,
                 "createdAt":1762905600001,"steerId":"steer-1","execution":"execution-1"}
        vectors=[{**vector,"textBytes":262144},receipt]
        vector={**vector,"text":"é"*131072}
    if args[1] == "show":
        print(json.dumps(vector))
    else:
        part = option("--part") or os.getenv("FAKE_HEAD_PART") or args[1]
        print(json.dumps({"runId":root,"vectors":vectors,"nextAfter":"vector-1"}))
elif args and args[0] == "status":
    saved = (log_path or "") + ".status." + args[1].replace("/", "_")
    if os.path.exists(saved):
        with open(saved) as stream:
            print(stream.read())
    elif reset and os.path.exists(reset):
        status = {"phase":"running","activeExecutions":[]}
        print(json.dumps(projection(args[1], status, "fresh-position")))
    elif os.environ.get("FAKE_WATCH_FAILURE") in ("early", "outage_failed_run"):
        print(json.dumps(projection(args[1], failed_status, "v2:2")))
    elif handoff and os.path.exists(handoff):
        running = {"phase": "running", "activeExecutions": []}
        print(json.dumps(projection(args[1], running, "child@v2:1")))
    else:
        print(json.dumps(projection(args[1], {"phase": "admitted"}, "v2:0"), ensure_ascii=False))
elif args and args[0] == "watch":
    if os.environ.get("FAKE_WATCH_PID"):
        with open(os.environ["FAKE_WATCH_PID"], "w") as handle:
            handle.write(str(os.getpid()))
    time.sleep(float(os.environ.get("FAKE_WATCH_DELAY", "0")))
    failure = os.environ.get("FAKE_WATCH_FAILURE")
    if handoff and not os.path.exists(handoff):
        with open(handoff, "w"):
            pass
        previous = projection(args[1], request_status(), "parent@v2:2")
        previous["cursor"] = previous.pop("atCursor")
        print(json.dumps(previous))
        raise SystemExit(0)
    if os.getenv("FAKE_HISTORY_PART") and option("--part") is None:
        previous = projection(args[1], request_status(), "previous:2")
        previous["cursor"] = previous.pop("atCursor")
        print(json.dumps(previous), flush=True)
        queued = projection(args[1], {"phase": "queued"}, "current@cloud:0")
        queued["cursor"] = queued.pop("atCursor")
        print(json.dumps(queued), flush=True)
    running = projection(
        args[1],
        {
            "phase": "running",
            "activeExecutions": [{"execution": "worker-1", "node": "worker"}],
        },
        "v2:1",
    )
    running["cursor"] = running.pop("atCursor")
    print(json.dumps(running), flush=True)
    if reset and not os.path.exists(reset):
        with open(reset, "w"):
            pass
        print("Reconnecting to target", file=sys.stderr)
        fail("history_reset", "history.reset", "history rewound; reload without after", {})
    if failure in ("outage", "outage_failed_run"):
        fail("target", "target.unavailable", "cannot reach target", {})
    if failure in ("early", "wrong_run"):
        run_id = "another-run" if failure == "wrong_run" else args[1]
        fail("run_failed", "run.failed", "run finished unsuccessfully", {"runId": run_id})
    if failure == "invalid_request":
        fail("invalid_request", "request.invalid", "target unknown not found", {})
    finished = projection(
        args[1],
        failed_status if failure in ("terminal", "outage_after_terminal") else {
            "phase": "finished",
            "terminalResult": {"status": "succeeded", "output": {"ok": True}},
        },
        "v2:2",
    )
    if os.environ.get("FAKE_SUSPEND") == "1":
        finished["status"] = {
            "phase":"suspended", "reason":"wait", "node":"cooldown",
            "createdAt":1762905600000, "wait":{"dueAt":1762992000000}, "metadata":{},
        }
    if os.environ.get("FAKE_REQUEST_STREAM_BYTES"):
        finished["status"] = request_status()
    finished["cursor"] = finished.pop("atCursor")
    if os.environ.get("FAKE_WATCH_FRAME_BYTES"):
        finished["padding"] = ""
        finished["padding"] = "x" * (
            int(os.environ["FAKE_WATCH_FRAME_BYTES"]) - len(json.dumps(finished))
        )
    if log_path:
        with open(log_path + ".status." + args[1].replace("/", "_"), "w") as stream:
            json.dump({**finished, "atCursor": finished["cursor"]}, stream)
    print(json.dumps(finished, ensure_ascii=False), flush=True)
    time.sleep(float(os.environ.get("FAKE_WATCH_HOLD_OPEN", "0")))
    if failure == "terminal":
        fail(
            "run_failed", "run.failed", "run finished unsuccessfully: worker_failed",
            {"runId": canonical(args[1])},
        )
    if failure == "outage_after_terminal":
        fail("target", "target.unavailable", "cannot reach target", {})
elif args and args[0] == "logs":
    event = {
        "runId": args[1],
        "cursor": "v2:3",
        "timestamp": 1725000000123,
        "record": {"level": "info", "target": "agent", "message": "done"},
    }
    if option("--execution") is not None:
        event["execution"] = option("--execution")
    print(json.dumps(event))
    if reset:
        print("Reconnecting to target", file=sys.stderr)
        fail("history_reset", "history.reset", "history rewound; reload without after", {})
elif args and args[0] == "discard-workspace":
    if args[1] == "missing":
        fail("run_not_found", "run.not_found", "run not found", {})
    if args[1] == "running":
        fail("invalid_request", "request.invalid", "run is running; use force-stop first", {})
    print(os.environ.get("FAKE_DISCARD_RESULT", json.dumps({
        "runId": canonical(args[1]),
        "discarded": args[1] != "empty",
    })))
elif args and args[0] == "force-stop":
    print(json.dumps(projection(
        args[1],
        {
            "phase": "finished",
            "terminalResult": {"status": "failed", "reason": "force_stopped"},
        },
        "v2:4",
    )))
else:
    print(f"zeroshot: unsupported fake arguments: {args}", file=sys.stderr)
    raise SystemExit(1)
"""


@pytest.fixture
def fake_native(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    """Install a fake sidecar and expose its invocation log to a test."""
    executable = (tmp_path / "fake sidecar" / "zeroshot.py").resolve()
    executable.parent.mkdir()
    executable.write_text(_FAKE_NATIVE, encoding="utf-8")
    create_subprocess_exec = asyncio.create_subprocess_exec

    async def launch(program: str, *args: str, **kwargs: Any) -> asyncio.subprocess.Process:
        # Windows cannot execute a shebang script. Only this fixture uses an interpreter;
        # keep NativeProcess's arguments, pipes, framing and child cleanup under test.
        if Path(program) == executable:
            return await create_subprocess_exec(sys.executable, program, *args, **kwargs)
        return await create_subprocess_exec(program, *args, **kwargs)

    monkeypatch.setattr(asyncio, "create_subprocess_exec", launch)
    log = tmp_path / "native.jsonl"
    monkeypatch.setenv("ZEROSHOT_PYTHON_NATIVE_BINARY", str(executable))
    monkeypatch.setenv("FAKE_ZEROSHOT_LOG", str(log))
    return log


def read_invocations(path: Path) -> list[dict[str, object]]:
    """Decode every fake-native invocation recorded at path."""
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]
