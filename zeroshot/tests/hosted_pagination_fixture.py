"""Execute the CLI and SDK against an authenticated pagination contract fixture."""

import asyncio
import json
import os
from pathlib import Path
import subprocess
import tempfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
from urllib.parse import parse_qs, urlsplit

from zeroshot import Client, HostedTarget

BINARY = os.environ["ZEROSHOT_PYTHON_NATIVE_BINARY"]
ROUTE = "/native-v2/run-list-page"
KIND = "zeroshot.hosted-run-list-page/v1"
FROZEN = Path(__file__).parents[1] / "src/native_v2_target/tests/hosted_authority/runtime_lanes/hosted-recovery-v1.json"
REPOSITORY = Path(__file__).parents[2]
REQUEST_VALUES = json.loads((REPOSITORY / "tests/fixtures/request-values.json").read_text(encoding="utf-8"))
DELIVERY_STATUS = json.loads((REPOSITORY / "protocol/openengine-cluster/v1/fixtures/native_v2_observation/delivery-status.json").read_text())["response"]["result"]["deliveryStatus"]
INBOX_STATUS = json.loads((REPOSITORY / "protocol/openengine-cluster/v1/fixtures/native_v2_observation/suspended-inbox.json").read_text())["status"]


def entry(index):
    value = {
        "runId": f"01900000-0000-7000-8000-{index:012d}",
        "title": "Retained approval",
        "size": "medium",
        "atCursor": "r5.1." + "a" * 64,
        "workspace": {"placement": "managed"},
        "workspaceRecovery": {"recoverable": True},
        "deliveryStatus": DELIVERY_STATUS,
        "status": {
            "phase": "suspended", "reason": "request", "node": "approval", "createdAt": 1000,
            "request": {"id": "approval", "text": "Approve? " * 256,
                        "values": REQUEST_VALUES,
                        "signals": {"decision": ["approved", "rejected"]},
                        "output": {"kind": "record", "fields": {}}, "expiresAt": 8000000000000},
            "metadata": {},
        },
    }
    if index in (1, 63):
        value["status"] = INBOX_STATUS
    return value


class Fixture:
    def __init__(self):
        self.runs = [entry(index) for index in range(63, 0, -1)]
        self.marker = {"kind": KIND, "route": ROUTE}
        self.discovery_version = 7
        self.requests = []
        self.failure = None
        owner = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def reply(self, value, status=200):
                body = json.dumps(value, ensure_ascii=False).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                if status == 302:
                    self.send_header("Location", owner.origin + "/native-v2/runs")
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                owner.requests.append(self.path)
                path = urlsplit(self.path)
                if path.path == "/.well-known/zeroshot-native-v2":
                    wire = json.loads(FROZEN.read_text().replace("ORIGIN", owner.origin))
                    wire["kind"] = f"zeroshot.native-v2-target/v{owner.discovery_version}"
                    wire["runPath"] = f"/native-v2/v{owner.discovery_version - 1}/run"
                    wire["extensions"]["hosted_runs"]["kind"] = f"zeroshot.hosted-runs/v{owner.discovery_version - 1}"
                    if owner.marker is not None:
                        wire["extensions"]["hosted_run_list_page"] = owner.marker
                    wire["extensions"]["api_key"] = {
                        "kind": "zeroshot.api-key-authentication/v1", "header": "Authorization",
                        "scheme": "Bearer", "organization_header": "X-Zeroshot-Organization",
                        "identity_path": "/machine", "delegations_path": "/delegations",
                    }
                    self.reply(wire)
                    return
                assert self.headers.get("Authorization") == "Bearer fixture-secret"
                if path.path == "/native-v2/runs":
                    # Intentionally ignores queries: a bad advertisement must never reach this.
                    self.reply({"runs": owner.runs})
                elif path.path == ROUTE:
                    assert self.headers.get("x-zeroshot-include-provider-retries") == "true"
                    query = parse_qs(path.query)
                    assert set(query) <= {"limit", "cursor"}
                    assert 1 <= int(query["limit"][0]) <= 50
                    if owner.failure:
                        status, body = owner.failure
                        self.reply(body, status)
                        return
                    cursor = query.get("cursor", [None])[0]
                    ids = [run["runId"] for run in owner.runs]
                    if cursor is not None and not (cursor.startswith("-p_") and cursor[3:] in ids):
                        self.reply({"code": "invalid_request", "message": "invalid or stale cursor"}, 400)
                        return
                    start = 0 if cursor is None else ids.index(cursor[3:]) + 1
                    end = start + int(query["limit"][0])
                    page = {"runs": owner.runs[start:end]}
                    if end < len(ids):
                        page["nextCursor"] = "-p_" + page["runs"][-1]["runId"]
                    self.reply(page)
                else:
                    self.reply({}, 404)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.origin = "http://127.0.0.1:" + str(self.server.server_port)
        self.thread = Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.temp = tempfile.TemporaryDirectory()
        self.env = {**os.environ, "ZEROSHOT_CONFIG_DIR": self.temp.name,
                    "ZEROSHOT_STATE_DIR": str(Path(self.temp.name) / "state"),
                    "ZEROSHOT_API_KEY": "fixture-secret",
                    "ZEROSHOT_ORGANIZATION": "00000000-0000-4000-8000-000000000001",
                    "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"}
        result = self.cli("target", "add", "fixture", "--url", self.origin)
        assert result.returncode == 0, result.stderr

    def cli(self, *args):
        return subprocess.run([BINARY, *args], env=self.env, capture_output=True, timeout=10)

    def listed(self, *args):
        before = len(self.requests)
        result = self.cli("list", "--target", "fixture", *args)
        inventory = [path for path in self.requests[before:] if path.startswith(ROUTE)]
        assert len(inventory) == 1, self.requests[before:]
        assert result.returncode == 0, result.stderr
        assert len(result.stdout) <= 262_144
        return json.loads(result.stdout)


fixture = Fixture()
try:
    assert len(json.dumps({"runs": fixture.runs}).encode()) > 65_536
    first = fixture.listed()
    assert len(first["runs"]) == 20 and first["runs"] == fixture.runs[:20]
    expected = list(fixture.runs)
    page = fixture.listed("--limit", "7")
    observed = list(page["runs"])
    fixture.runs.insert(0, entry(64))
    while "nextCursor" in page:
        page = fixture.listed("--limit", "11", "--cursor", page["nextCursor"])
        observed.extend(page["runs"])
    assert observed == expected
    before = len(fixture.requests)
    invalid = fixture.cli("list", "--target", "fixture", "--cursor", "stale")
    assert invalid.returncode and not invalid.stdout and b"stale cursor" in invalid.stderr
    assert len([p for p in fixture.requests[before:] if p.startswith(ROUTE)]) == 1
    for version in [5, 6]:
        fixture.discovery_version = version
        for flags in [(), ("--limit", "1")]:
            before = len(fixture.requests)
            invalid = fixture.cli("list", "--target", "fixture", *flags)
            assert invalid.returncode and not invalid.stdout
            assert not any(p.startswith((ROUTE, "/native-v2/runs")) for p in fixture.requests[before:])
    fixture.discovery_version = 7
    for marker in [None, True, {"kind": KIND, "route": "/native-v2/runs"}]:
        fixture.marker = marker
        for flags in [(), ("--limit", "1")]:
            before = len(fixture.requests)
            invalid = fixture.cli("list", "--target", "fixture", *flags)
            assert invalid.returncode and not invalid.stdout and b"incompatible" in invalid.stderr
            assert not any(p.startswith((ROUTE, "/native-v2/runs")) for p in fixture.requests[before:])
    fixture.marker = {"kind": KIND, "route": ROUTE}
    for status in [302, 400, 413, 422, 500]:
        fixture.failure = (status, {"code": "list_refused", "message": "bounded refusal"})
        before = len(fixture.requests)
        invalid = fixture.cli("list", "--target", "fixture")
        assert invalid.returncode and not invalid.stdout
        assert len([p for p in fixture.requests[before:] if p.startswith(ROUTE)]) == 1
        assert not any(p.startswith("/native-v2/runs") for p in fixture.requests[before:])
    fixture.failure = None
    local = fixture.cli("list")
    assert local.returncode == 0 and local.stdout == b'{"runs":[]}\n'
    invalid = fixture.cli("list", "--limit", "20")
    assert invalid.returncode and not invalid.stdout and b"hosted target" in invalid.stderr

    async def sdk():
        async with Client(target=HostedTarget("fixture"), environment=fixture.env) as client:
            runs = await client.list_runs()
            assert [run.run_id for run in runs] == [run["runId"] for run in fixture.runs]
            for run, expected in zip(runs, fixture.runs, strict=True):
                if expected["status"]["reason"] == "inbox":
                    assert run.request is None and run.inbox_wait == INBOX_STATUS["inbox"]
                else:
                    assert run.request is not None and run.request.values == REQUEST_VALUES
            assert all(run.delivery_status is not None and run.delivery_status.head_revision == DELIVERY_STATUS["headRevision"] for run in runs)

    asyncio.run(sdk())
    print("Hosted pagination CLI/SDK contract passed: 64 runs; aggregate history exceeds 64 KiB")
finally:
    fixture.server.shutdown()
    fixture.server.server_close()
    fixture.thread.join()
    fixture.temp.cleanup()
