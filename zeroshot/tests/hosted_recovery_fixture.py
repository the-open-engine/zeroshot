"""Fixture evidence only: no deployed Platform support or private storage implementation."""

import asyncio
import copy
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
import uuid
from urllib.parse import parse_qs, urlparse

from zeroshot import Client, HostedTarget, InvalidRequestError, TargetError

BINARY = os.environ["ZEROSHOT_PYTHON_NATIVE_BINARY"]
FROZEN = (
    Path(__file__).parents[1]
    / "src/native_v2_target/tests/hosted_authority/runtime_lanes/hosted-recovery-v1.json"
)


class Fixture:
    def __init__(self, version):
        self.version = version
        self.requests = []
        self.receipts = {}
        self.points = ["C1", "C2", "C3"]
        self.drop = False
        self.head = "private-old"
        self.requesting = False
        self.log_gate = None
        owner = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                version = owner.version
                if urlparse(self.path).path == "/native-v2/runs/logical/logs":
                    gate = owner.log_gate
                    if gate is not None:
                        gate[0].set()
                        assert gate[1].wait(20), "delayed log request was never released"
                    owner.requests.append(("GET", self.path, None))
                    if gate is not None:
                        # The preceding CLI has already detached from this withheld response.
                        gate[2].set()
                        return
                    self.reply(
                        {"type": "closed", "reason": "done"},
                        media_type="application/x-ndjson",
                    )
                    return
                owner.requests.append(("GET", self.path, None))
                if self.path == "/.well-known/zeroshot-native-v2":
                    wire = json.loads(
                        FROZEN.read_text().replace("ORIGIN", owner.origin)
                    )
                    wire["extensions"]["hosted_workspace_recovery"]["kind"] = (
                        "openengine.hosted-workspace-recovery/" + version
                    )
                    if version == "v2":
                        wire["kind"] = "zeroshot.native-v2-target/v6"
                        wire["extensions"]["hosted_runs"]["kind"] = "zeroshot.hosted-runs/v5"
                        wire["runPath"] = "/native-v2/v5/run"
                        recovery = wire["extensions"]["hosted_workspace_recovery"]["route_templates"]
                        for name, route in recovery.items():
                            recovery[name] = route.replace("/native-v2/", "/native-v2/v5/")
                        wire["extensions"]["workspace_preservation"] = {
                            "kind": "openengine.workspace-preservation/v1"
                        }
                    wire["extensions"]["api_key"] = {
                        "kind": "zeroshot.api-key-authentication/v1",
                        "header": "Authorization",
                        "scheme": "Bearer",
                        "organization_header": "X-Zeroshot-Organization",
                        "identity_path": "/machine",
                        "delegations_path": "/delegations",
                    }
                    self.reply(wire)
                elif self.path.startswith("/native-v2/runs/logical"):
                    assert "partId" not in parse_qs(urlparse(self.path).query)
                    selected = owner.head
                    status = {
                        "phase": "finished",
                        "terminalResult": {"status": "failed", "reason": "worker_failed"},
                    }
                    if owner.requesting:
                        status = {
                            "phase": "suspended", "reason": "request", "node": "approval",
                            "createdAt": 1000,
                            "request": {
                                "id": "question-" + selected, "text": "Approve " + selected + "?",
                                "signals": {"decision": ["approved", "rejected"]},
                                "output": {"kind": "record", "fields": {}},
                                "expiresAt": 8000000000000,
                            },
                        }
                    self.reply(
                        {
                            "runId": "logical",
                            "title": "Frozen legacy",
                            "size": "medium",
                            "atCursor": "r5.1." + "a" * 64,
                            "workspaceRecovery": {"recoverable": True},
                            "status": status,
                        }
                    )
                else:
                    self.reply({}, 404)

            def do_POST(self):
                version = owner.version
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                owner.requests.append(("POST", self.path, body))
                if (
                    body.get("from", {}).get("checkpointId") == "removed"
                    or body.get("fromCheckpoint") == "removed"
                ):
                    self.reply(
                        {
                            "error": {
                                "code": "checkpoint_removed",
                                "message": "Removed checkpoint",
                            }
                        },
                        409,
                    )
                    return
                if self.path.endswith("/resume"):
                    key = body.get("operationKey")
                    if version == "v2":
                        assert not {"partId", "successorPartId", "answeredBy"}.intersection(body)
                        if key in owner.receipts:
                            assert body == owner.receipts[key]
                        elif body.get("from", {}).get("kind") == "checkpoint":
                            owner.points[:] = ["C1"]
                            owner.receipts[key] = copy.deepcopy(body)
                        owner.head = "private-new"
                    if owner.drop:
                        owner.drop = False
                        self.connection.shutdown(socket.SHUT_RDWR)
                        self.connection.close()
                        return
                    self.reply(
                        {"runId": "logical"}
                    )
                elif self.path.endswith("/checkpoints"):
                    if body.get("after") == "removed":
                        self.reply(
                            {
                                "error": {
                                    "code": "checkpoint_removed",
                                    "message": "Removed checkpoint",
                                }
                            },
                            409,
                        )
                        return
                    result = {
                        "runId": "logical",
                        "checkpoints": [
                            {
                                "checkpointId": "C1",
                                "sequence": 1,
                                "node": "work",
                                "mapIndices": [],
                                "loopIterations": [],
                                "createdAt": 1000,
                            }
                        ],
                    }
                    self.reply(result)
                elif self.path.endswith("/export-workspace"):
                    self.send_response(200)
                    self.send_header("Content-Type", "application/x-tar")
                    self.send_header("Content-Length", "1024")
                    self.end_headers()
                    self.wfile.write(bytes(1024))
                else:
                    self.reply({}, 404)

            def reply(self, value, status=200, *, media_type="application/json"):
                encoded = (json.dumps(value) + "\n").encode()
                self.send_response(status)
                self.send_header("Content-Type", media_type)
                self.send_header("Content-Length", str(len(encoded)))
                self.end_headers()
                self.wfile.write(encoded)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.origin = "http://127.0.0.1:" + str(self.server.server_port)
        self.thread = Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.temp = tempfile.TemporaryDirectory()
        self.env = {
            **os.environ,
            "ZEROSHOT_CONFIG_DIR": self.temp.name,
            "ZEROSHOT_API_KEY": "fixture-secret",
            "ZEROSHOT_ORGANIZATION": "00000000-0000-4000-8000-000000000001",
            "NO_PROXY": "127.0.0.1,localhost",
            "no_proxy": "127.0.0.1,localhost",
        }
        result = subprocess.run(
            [BINARY, "target", "add", "fixture", "--url", self.origin],
            env=self.env,
            capture_output=True,
            timeout=10,
        )
        assert result.returncode == 0, result.stderr
        self.requests.clear()

    def cli(self, *args, success=True):
        result = subprocess.run(
            [BINARY, *args, "--target", "fixture"],
            env=self.env,
            capture_output=True,
            timeout=10,
        )
        assert (result.returncode == 0) == success, result.stderr
        return result

    def close(self):
        if self.log_gate is not None:
            self.log_gate[1].set()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()
        self.temp.cleanup()


async def sdk(fixture):
    previous = os.environ.copy()
    os.environ.update(fixture.env)
    try:
        async with Client(target=HostedTarget("fixture")) as client:
            run = client.get_run("logical")
            await run.status()
            for selection in ({}, {"from_checkpoint": "C1"}, {"restart": True}):
                before = len(fixture.requests)
                try:
                    await run.resume(**selection)
                except InvalidRequestError as error:
                    assert "requires operation_key" in str(error), str(error)
                else:
                    raise AssertionError("recovery hid an automatically generated key")
                assert not any("/runs/" in path for _, path, _ in fixture.requests[before:])
            key = str(uuid.uuid4())
            fixture.drop = True
            try:
                await run.resume(from_checkpoint="C1", operation_key=key)
            except TargetError:
                assert key in fixture.receipts
            else:
                raise AssertionError("fixture did not lose the accepted response")
        fixture.points.append("C4")
        fixture.head = "private-after-c4"
        async with Client(target=HostedTarget("fixture")) as client:
            run = client.get_run("logical")
            assert (await run.resume(from_checkpoint="C1", operation_key=key)).id == run.id
            assert fixture.points == ["C1", "C4"]
            await run.resume(from_checkpoint="C1", operation_key="sdk-rewind")
            assert fixture.points == ["C1"]
            await run.resume(restart=True, operation_key="sdk-restart")
            await run.answer({"signals": {"decision": "yes"}, "output": {}}, request_id="question")
            inventory = await run.checkpoints()
            assert inventory.run_id == "logical" and inventory.checkpoints[0].id == "C1"
            output = Path(fixture.temp.name) / "export.tar"
            assert await run.export_workspace(output, from_checkpoint="C1") == output
            assert output.stat().st_size == 1024
            before = len(fixture.requests)
            try:
                await run.answer({"signals": {}, "output": {}})
            except TypeError:
                pass
            else:
                raise AssertionError("SDK accepted an unaddressed answer")
            assert not any(path.endswith("/resume") for _, path, _ in fixture.requests[before:])
    finally:
        os.environ.clear()
        os.environ.update(previous)


legacy = Fixture("v2")
try:
    legacy.version = "v1"
    refused = legacy.cli("resume", "logical", "--restart", success=False)
    assert b"upgrade" in refused.stderr, refused.stderr
    assert not any(method == "POST" for method, _, _ in legacy.requests)
finally:
    legacy.close()

fixture = Fixture("v2")
try:
    answer = Path(fixture.temp.name) / "answer.json"
    answer.write_text(json.dumps({"signals": {"decision": "approved"}, "output": {}}))
    for args in (("answer", "logical", "--input", str(answer)),
                 ("resume", "logical", "--part", "private-old")):
        before = len(fixture.requests)
        fixture.cli(*args, success=False)
        assert not any(method == "POST" for method, _, _ in fixture.requests[before:])
    args = ("resume", "logical", "--from-checkpoint", "C1", "--operation-key", "lost-response")
    fixture.drop = True
    failed = fixture.cli(*args, success=False)
    assert b"lost-response" in failed.stderr
    fixture.points.append("C4")
    fixture.cli(*args)
    assert fixture.points == ["C1", "C4"]
    fixture.cli("resume", "logical", "--from-checkpoint", "C1", "--operation-key", "intentional")
    assert fixture.points == ["C1"]
    fixture.requests.clear()
    generated = fixture.cli("resume", "logical")
    body = next(body for _, path, body in fixture.requests if path.endswith("/resume"))
    assert body["operationKey"].encode() in generated.stderr
    assert "from" not in body and "partId" not in body
    asyncio.run(sdk(fixture))
    fixture.cli("checkpoints", "logical", "--after", "removed", success=False)
    fixture.requests.clear()
    fixture.cli("resume", "logical", "--from-checkpoint", "removed", "--operation-key", "removed-point", success=False)
    destination = Path(fixture.temp.name) / "removed.tar"
    fixture.cli("export-workspace", "logical", "--from-checkpoint", "removed", "--output", str(destination), success=False)
    assert not destination.exists()
    posts = [body for method, _, body in fixture.requests if method == "POST"]
    assert len(posts) == 2
    assert posts[0]["from"] == {"kind": "checkpoint", "checkpointId": "removed"}
    assert posts[1]["fromCheckpoint"] == "removed"
    for method, _, body in fixture.requests:
        if method == "POST":
            assert not {"partId", "currentPartId", "successorPartId"}.intersection(body)
finally:
    fixture.close()
print("Hosted v5 CLI/SDK keyed recovery, lost replies, exact export and v4 refusal passed")
