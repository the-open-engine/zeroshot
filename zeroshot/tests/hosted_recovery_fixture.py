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
from threading import Event, Thread
import uuid
from urllib.parse import parse_qs, urlparse

from zeroshot import Client, HostedTarget, InvalidRequestError, SubmissionConflictError, TargetError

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
                    selected = parse_qs(urlparse(self.path).query).get("partId", [owner.head])[0]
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
                            "partId": selected,
                            "currentPartId": owner.head,
                            "title": "Frozen legacy",
                            "size": "medium",
                            "atCursor": "v2:1",
                            "workspaceRecovery": {"recoverable": True},
                            "status": status,
                        }
                    )
                else:
                    self.reply({}, 404)

            def do_POST(self):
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
                        assert "successorPartId" not in body
                        if key in owner.receipts:
                            assert body == owner.receipts[key]
                        elif body.get("partId") not in (None, owner.head):
                            self.reply(
                                {
                                    "error": {
                                        "code": "stale_part",
                                        "message": "Explicit pin is stale",
                                    }
                                },
                                409,
                            )
                            return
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
                        {
                            "runId": "logical",
                            "currentPartId": "private-new",
                            "resumedFromPartId": "private-old",
                        }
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
                    if version == "v1":
                        result["partId"] = "private-old"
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
    # Each native JSON call starts a fresh CLI process. Observed status must never silently pin v2.
    previous = os.environ.copy()
    os.environ.update(fixture.env)
    try:
        async with Client(target=HostedTarget("fixture")) as client:
            run = client.get_run("logical")
            await run.status()
            if fixture.version == "v1":
                await run.resume(from_checkpoint="C1", discard_workspace_changes=True)
                inventory = await run.checkpoints()
                assert inventory.run_id == "logical"
                assert inventory.checkpoints[0].id == "C1"
                return
            await run.resume(operation_key="sdk-key")
            await run.resume(from_checkpoint="C1", operation_key="sdk-rewind")
            await run.resume(
                restart=True, operation_key="sdk-root", part_id="private-new"
            )
            await run.answer(
                {"signals": {"decision": "yes"}, "output": {}}, request_id="question"
            )
            inventory = await run.checkpoints()
            assert inventory.run_id == "logical" and inventory.checkpoints[0].id == "C1"
            output = Path(fixture.temp.name) / "export.tar"
            assert await run.export_workspace(output, from_checkpoint="C1") == output
            assert output.stat().st_size == 1024
    finally:
        os.environ.clear()
        os.environ.update(previous)


async def sdk_v1_key_refusal(fixture):
    previous = os.environ.copy()
    os.environ.update(fixture.env)
    try:
        async with Client(target=HostedTarget("fixture")) as client:
            run = client.get_run("logical")
            await run.status()
            before = len(fixture.requests)
            try:
                await run.resume(operation_key="v2-only")
            except InvalidRequestError as error:
                assert "requires hosted workspace recovery v2" in str(error)
            else:
                raise AssertionError("v1 accepted a v2-only key")
            assert not any("/runs/" in path for _, path, _ in fixture.requests[before:])
    finally:
        os.environ.clear()
        os.environ.update(previous)


async def sdk_v2_serial_refusal(fixture):
    previous = os.environ.copy()
    os.environ.update(fixture.env)
    fixture.requesting = True
    try:
        async with Client(target=HostedTarget("fixture")) as client:
            run = client.get_run("logical")
            await run.status()
            for pin in (None, fixture.head):
                before = len(fixture.requests)
                try:
                    await run.answer({"signals": {"decision": "approved"}, "output": {}}, part_id=pin)
                except InvalidRequestError as error:
                    assert "hosted v2 answers require requestId" in str(error)
                else:
                    raise AssertionError("hosted v2 guessed a serial request identity")
                assert not any(path.endswith("/resume") for _, path, _ in fixture.requests[before:])
    finally:
        fixture.requesting = False
        os.environ.clear()
        os.environ.update(previous)


async def sdk_legacy_observed_guards(fixture):
    previous = os.environ.copy()
    os.environ.update(fixture.env)
    try:
        fixture.requesting = True
        async with Client(target=HostedTarget("fixture")) as client:
            run = client.get_run("logical")
            shown = await run.status()
            assert shown.request is not None and shown.request.id == "question-private-old"
            fixture.head = "private-question-two"
            for action in (
                lambda: run.answer({"signals": {"decision": "approved"}, "output": {}}),
                lambda: run.resume(restart=True),
            ):
                before = len(fixture.requests)
                try:
                    await action()
                except SubmissionConflictError as error:
                    assert "current run part is private-question-two" in str(error), str(error)
                else:
                    raise AssertionError("SDK lost the caller's observed legacy head guard")
                requests = fixture.requests[before:]
                assert not any(path.endswith("/resume") for _, path, _ in requests)
                assert any(
                    method == "GET"
                    and parse_qs(urlparse(path).query).get("partId") == ["private-old"]
                    for method, path, _ in requests
                )
    finally:
        fixture.head = "private-old"
        fixture.requesting = False
        os.environ.clear()
        os.environ.update(previous)


async def sdk_retained_recovery_key(fixture):
    previous = os.environ.copy()
    os.environ.update(fixture.env)
    try:
        async with Client(target=HostedTarget("fixture")) as client:
            run = client.get_run("logical")
            for selection in ({}, {"from_checkpoint": "C1"}, {"restart": True}):
                before = len(fixture.requests)
                try:
                    await run.resume(**selection)
                except InvalidRequestError as error:
                    assert "requires operation_key" in str(error)
                else:
                    raise AssertionError("SDK v2 recovery hid an automatically generated key")
                assert not any("/runs/" in path for _, path, _ in fixture.requests[before:])

            # The caller owns the identity before starting the native process, including failure.
            key = str(uuid.uuid4())
            selection = {"from_checkpoint": "C1", "part_id": fixture.head}
            fixture.drop = True
            try:
                await run.resume(**selection, operation_key=key)
            except TargetError:
                assert key in fixture.receipts
            else:
                raise AssertionError("fixture did not lose the accepted rewind response")
        fixture.points.append("C4")
        fixture.head = "private-after-c4"
        assert selection["part_id"] != fixture.head
        # Reconstruct both SDK and native clients. Replay precedes the now-stale explicit pin.
        async with Client(target=HostedTarget("fixture")) as client:
            run = client.get_run("logical")
            await run.resume(**selection, operation_key=key)
            assert fixture.points == ["C1", "C4"]
            await run.resume(from_checkpoint="C1", operation_key=str(uuid.uuid4()))
            assert fixture.points == ["C1"]
    finally:
        os.environ.clear()
        os.environ.update(previous)


for version in ("v1", "v2"):
    fixture = Fixture(version)
    try:
        if version == "v1":
            asyncio.run(sdk_legacy_observed_guards(fixture))
            fixture.requests.clear()
            rejected = fixture.cli("resume", "logical", "--restart", success=False)
            assert b"cannot preserve the current workspace" in rejected.stderr
            assert not any(path.endswith("/resume") for _, path, _ in fixture.requests)
            fixture.requests.clear()
            # Force a diagnostic read to outlive this resume and the request-log reset.
            started, release, finished = Event(), Event(), Event()
            fixture.log_gate = (started, release, finished)
            fixture.cli(
                "resume", "logical", "--from-checkpoint", "C1", "--discard-workspace-changes"
            )
            assert started.is_set()
            post = next(
                body for _, path, body in fixture.requests if path.endswith("/resume")
            )
            assert post["partId"] == "private-old" and isinstance(
                post["successorPartId"], str
            )
            fixture.requests.clear()
            # Refusal assertions own a fresh server/log, including the SDK's native processes.
            refusal = Fixture("v1")
            try:
                release.set()
                assert finished.wait(5), "preceding diagnostic request did not drain"
                assert any("/logs?" in path for _, path, _ in fixture.requests)
                rejected = refusal.cli(
                    "resume", "logical", "--operation-key", "v2-only", success=False
                )
                assert b"requires hosted workspace recovery v2" in rejected.stderr
                assert not any("/runs/" in path for _, path, _ in refusal.requests)
                asyncio.run(sdk_v1_key_refusal(refusal))
            finally:
                release.set()
                fixture.log_gate = None
                refusal.close()
            # Real log reads receive the frozen-v1 NDJSON closed frame, not a status object.
            fixture.cli("logs", "logical")
            fixture.cli("checkpoints", "logical")
            fixture.requests.clear()
            asyncio.run(sdk(fixture))
            post = next(
                body for _, path, body in fixture.requests if path.endswith("/resume")
            )
            assert post["partId"] == "private-old" and "successorPartId" in post
            assert "operationKey" not in post
        else:
            fixture.requesting = True
            answer = Path(fixture.temp.name) / "serial-answer.json"
            answer.write_text(json.dumps({"signals": {"decision": "approved"}, "output": {}}))
            for pin in ((), ("--part", fixture.head)):
                before = len(fixture.requests)
                refused = fixture.cli("answer", "logical", *pin, "--input", str(answer), success=False)
                assert b"hosted v2 answers require requestId" in refused.stderr
                assert not any(path.endswith("/resume") for _, path, _ in fixture.requests[before:])
            asyncio.run(sdk_v2_serial_refusal(fixture))
            args = (
                "resume",
                "logical",
                "--part",
                "private-old",
                "--from-checkpoint",
                "C1",
                "--operation-key",
                "lost-response",
            )
            fixture.drop = True
            failed = fixture.cli(*args, success=False)
            assert b"lost-response" in failed.stderr
            fixture.points.append("C4")
            fixture.cli(*args)
            assert fixture.points == ["C1", "C4"]
            fixture.cli(
                "resume",
                "logical",
                "--from-checkpoint",
                "C1",
                "--operation-key",
                "intentional",
            )
            assert fixture.points == ["C1"]
            fixture.requests.clear()
            generated = fixture.cli("resume", "logical")
            body = next(
                body for _, path, body in fixture.requests if path.endswith("/resume")
            )
            assert body["operationKey"].encode() in generated.stderr
            assert "from" not in body and "partId" not in body
            asyncio.run(sdk_retained_recovery_key(fixture))
            fixture.requests.clear()
            asyncio.run(sdk(fixture))
            posts = [
                body for _, path, body in fixture.requests if path.endswith("/resume")
            ]
            assert posts[0] == {
                "runId": "logical", "operationKey": "sdk-key", "discardWorkspaceChanges": False
            }
            assert posts[1]["from"] == {"kind": "checkpoint", "checkpointId": "C1"}
            assert posts[2]["partId"] == "private-new" and posts[2]["from"] == {
                "kind": "restart"
            }
            assert posts[3] == {
                "runId": "logical",
                "discardWorkspaceChanges": False,
                "from": {
                    "kind": "answer",
                    "requestId": "question",
                    "signals": {"decision": "yes"},
                    "output": {},
                },
            }
            exported = next(
                body
                for _, path, body in fixture.requests
                if path.endswith("/export-workspace")
            )
            assert exported == {"runId": "logical", "fromCheckpoint": "C1"}
            fixture.cli("checkpoints", "logical", "--after", "removed", success=False)
            fixture.requests.clear()
            fixture.cli(
                "resume",
                "logical",
                "--from-checkpoint",
                "removed",
                "--operation-key",
                "removed-point",
                success=False,
            )
            failed_export = Path(fixture.temp.name) / "removed.tar"
            fixture.cli(
                "export-workspace",
                "logical",
                "--from-checkpoint",
                "removed",
                "--output",
                str(failed_export),
                success=False,
            )
            assert not failed_export.exists()
            posts = [body for method, _, body in fixture.requests if method == "POST"]
            assert len(posts) == 2
            assert posts[0]["from"] == {"kind": "checkpoint", "checkpointId": "removed"}
            assert posts[1]["fromCheckpoint"] == "removed"
    finally:
        fixture.close()
print("Frozen v1 and hosted v2 CLI/SDK process contracts passed")
