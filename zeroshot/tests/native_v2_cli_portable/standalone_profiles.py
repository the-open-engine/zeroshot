"""Portable CLI/UI profile acceptance; deterministic graph, no provider calls."""

import copy
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid


binary = os.environ["ZEROSHOT_PYTHON_NATIVE_BINARY"]
root = Path(sys.argv[1])
env = dict(os.environ, ZEROSHOT_CONFIG_DIR=str(root / "client-config"))
env.pop("ZEROSHOT_API_KEY", None)
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def cli(*args, ok=True):
    result = subprocess.run(
        [binary, *args], env=env, capture_output=True, text=True, timeout=30
    )
    assert (result.returncode == 0) == ok, (args, result.stdout, result.stderr)
    return (
        (json.loads(result.stdout) if result.stdout.strip() else None)
        if ok
        else result.stderr
    )


def request(path, body=None, status=200, headers=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(
        origin + path,
        data=data,
        headers={"Content-Type": "application/json", **(headers or {})},
    )
    try:
        response = opener.open(req, timeout=10)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        value = json.load(response)
        assert response.status == status, (path, response.status, value)
        return value


def api(operation, body, **kwargs):
    return request("/native-v2/profiles/" + operation, body, **kwargs)


def check_refused_profile_upload_cleanup(graph, runtime):
    graph = copy.deepcopy(graph)
    fields = graph["initialInput"]["fields"]
    fields["file"] = {"required": False, "type": {"kind": "filepath"}}
    fields["metadata"] = {
        "required": False,
        "type": {
            "kind": "record",
            "fields": {
                name: {"required": True, "type": {"kind": "string"}}
                for name in ["kind", "runId", "operation"]
            },
        },
    }
    api("set", {"name": "files", "graph": graph, "runtime": runtime})
    source = root / "upload.txt"
    source.write_text("private upload bytes")
    input_file = root / "cleanup-input.json"
    input_file.write_text(json.dumps({"task": "original"}))
    launch = (
        "run",
        "--title",
        "Profile upload cleanup",
        "--target",
        "standalone",
        "--profile",
        "org:files",
        "--workspace",
        "--input",
        str(input_file),
        "--detach",
        "--submission-key",
        "profile-upload-cleanup",
    )
    accepted = cli(*launch)

    def stage(label):
        return cli(
            "file", "stage", str(source), "--operation", label, "--target", "standalone"
        )

    def live_uploads():
        catalog = json.loads((root / "target-store/files/catalog.json").read_text())
        return {
            key
            for key, pin in catalog["pins"].items()
            if pin.get("expires_at") and pin.get("blob")
        }

    preserved = stage("scalar-lookalike")
    scalar_pins = live_uploads()
    assert len(scalar_pins) == 1
    # The mutable catalog deliberately reverses the two fields' authority. Cleanup must use
    # the accepted schema, reclaiming only the declared filepath and keeping scalar lookalikes.
    fields["file"]["type"] = {"kind": "string"}
    fields["metadata"]["type"] = {"kind": "filepath"}
    api("set", {"name": "files", "graph": graph, "runtime": runtime})
    conflicting = {
        "runId": "019aa000-0000-7000-8000-000000000091",
        "profile": {"name": "files", "scope": "org"},
        "title": "Profile upload cleanup",
        "initialInput": {
            "task": "changed",
            "file": stage("after-edit"),
            "metadata": preserved,
        },
        "workspace": {"placement": "managed"},
        "submissionKey": "profile-upload-cleanup",
        "connections": {},
    }
    assert len(live_uploads()) == 2
    api("run", conflicting, status=409)
    assert live_uploads() == scalar_pins
    api("delete", {"name": "files"})
    # The actual CLI also reaches refusal and cleanup using its saved preparation after deletion.
    conflicting["initialInput"]["file"] = stage("after-delete")
    input_file.write_text(json.dumps(conflicting["initialInput"]))
    assert "conflict" in cli(*launch, ok=False).lower()
    assert live_uploads() == scalar_pins
    input_file.write_text(json.dumps({"task": "original"}))
    assert cli(*launch) == accepted


with socket.socket() as reservation:
    reservation.bind(("127.0.0.1", 0))
    port = reservation.getsockname()[1]
origin = f"http://127.0.0.1:{port}"
log = (root / "profile-target.log").open("w+")


def start_server():
    return subprocess.Popen(
        [
            binary,
            "target",
            "serve",
            "--listen",
            f"127.0.0.1:{port}",
            "--public-origin",
            origin,
            "--storage",
            str(root / "target-store"),
        ],
        env=env,
        stdout=log,
        stderr=log,
    )


def wait_server():
    deadline = time.monotonic() + 30
    while True:
        try:
            return request("/.well-known/zeroshot-native-v2")
        except (OSError, urllib.error.URLError):
            assert server.poll() is None
            assert time.monotonic() < deadline
            time.sleep(0.05)


server = start_server()
try:
    discovery = wait_server()
    # Registration itself discovers the live target.
    cli("target", "add", "standalone", "--url", origin, "--direct")
    bootstrap = request("/ui/api/bootstrap")
    template = next(
        t for t in bootstrap["templates"] if t["id"] == "single-worker:none"
    )
    graph = copy.deepcopy(template["graph"])
    graph["root"] = {
        "kind": "succeed",
        "name": "done",
        "output": {"kind": "null"},
        "bindings": [],
    }
    runtime = {
        "harness": "codex",
        "provider": "openai",
        "nodes": {},
        "activeMemory": {"graph": False, "repository": False},
        "globalAgents": {"postmortem": {"enabled": False}},
    }
    document = {
        "name": "from-ui",
        "graph": graph,
        "runtime": runtime,
        "expectedRevision": None,
    }
    browser_headers = {"x-zeroshot-workspace": bootstrap["workspace"]["id"]}
    saved = request("/ui/api/profiles", document, headers=browser_headers)
    for scope in [[], ["--scope", "user"], ["--scope", "org"]]:
        listed = cli("profile", "list", "--target", "standalone", *scope)
        assert listed["profiles"][0]["id"] == saved["profile"]["id"]
        assert listed["profiles"][0]["scope"] == "org"
        shown = cli("profile", "show", "from-ui", "--target", "standalone", *scope)
        assert shown["id"] == saved["profile"]["id"]
        assert shown["scope"] == "org"
    assert discovery["extensions"]["run_profiles"]["kind"] == "zeroshot.run-profiles/v1"

    graph_file, runtime_file = (
        root / "profile-graph.json",
        root / "profile-runtime.json",
    )
    graph_file.write_text(json.dumps(graph))
    runtime_file.write_text(json.dumps(runtime))

    def set_profile(name, scope=(), default=False):
        return cli(
            "profile",
            "set",
            name,
            "--target",
            "standalone",
            *scope,
            "--graph",
            str(graph_file),
            "--runtime-config",
            str(runtime_file),
            *(["--default"] if default else []),
        )

    graph["root"]["name"] = "edited"
    graph_file.write_text(json.dumps(graph))
    updated = set_profile("from-ui")
    assert updated["profile"]["id"] == saved["profile"]["id"]
    browser = request("/ui/api/profiles/from-ui")
    assert browser["profile"]["graph"]["root"]["name"] == "edited"
    document["expectedRevision"] = saved["revision"]
    request("/ui/api/profiles", document, status=409, headers=browser_headers)
    assert browser["revision"] != saved["revision"]

    scopes = [{}, {"scope": "user"}, {"scope": "org"}]
    # Every API alias shares both the catalog and the single default, including omitted scope.
    for selected in scopes:
        replaced = api(
            "set",
            {
                **selected,
                "name": "from-ui",
                "graph": graph,
                "runtime": runtime,
                "setDefault": True,
            },
        )
        assert replaced["profile"]["id"] == saved["profile"]["id"]
        assert replaced["profile"]["isDefault"]
        api("default", {**selected, "name": "from-ui"})
        for observed in scopes:
            result = api("list", observed)["profiles"]
            assert (
                len(result) == 1
                and result[0]["isDefault"]
                and result[0]["scope"] == "org"
            )
            assert (
                api("show", {**observed, "name": "from-ui"})["id"]
                == saved["profile"]["id"]
            )
            cleared = api("default", observed)
            assert cleared == {"scope": "org", "name": None}
            assert not api("show", {"name": "from-ui"})["isDefault"]
            api("default", {**selected, "name": "from-ui"})
    for scope in [[], ["--scope", "user"], ["--scope", "org"]]:
        created = set_profile("from-cli", scope, default=True)
        assert created["profile"]["scope"] == "org" and created["profile"]["isDefault"]
        assert (
            request("/ui/api/profiles/from-cli")["profile"]["id"]
            == created["profile"]["id"]
        )
        for other in [[], ["--scope", "user"], ["--scope", "org"]]:
            cleared = cli("profile", "default", "--target", "standalone", *other)
            assert cleared == {"scope": "org", "name": None}
            cli("profile", "default", "from-cli", "--target", "standalone", *scope)
        cli("profile", "remove", "from-cli", "--target", "standalone", *scope)
        assert not any(
            p["name"] == "from-cli" for p in request("/ui/api/profiles")["profiles"]
        )

    # Native validation and browser boundary apply equally to the new routes.
    api("set", {"name": "invalid", "graph": {}, "runtime": runtime}, status=400)
    for bad in [None, "other", {}, 1]:
        api("list", {"scope": bad}, status=400)
    api("run", {}, status=400)
    api("run", [], status=400)
    api("list", {}, status=403, headers={"Origin": "https://elsewhere.invalid"})
    api(
        "delete",
        {"name": "from-ui"},
        status=403,
        headers={"Sec-Fetch-Site": "cross-site"},
    )
    api("set", {"padding": "x" * (2 * 1024 * 1024)}, status=400)

    # Exercise the public CLI submission route, with source-free managed workspace placement.
    input_file = root / "profile-input.json"
    input_file.write_text(json.dumps({"task": "profile acceptance"}))
    launch_args = (
        "run",
        "--title",
        "Standalone profile acceptance",
        "--target",
        "standalone",
        "--profile",
        "org:from-ui",
        "--workspace",
        "--input",
        str(input_file),
        "--detach",
        "--submission-key",
        "standalone-cli-retry",
    )
    input_file.write_text("{}")
    cli(*launch_args, ok=False)
    input_file.write_text(json.dumps({"task": "profile acceptance"}))
    launched = cli(*launch_args)
    run_id = launched["runId"]
    deadline = time.monotonic() + 30
    while True:
        status = cli("status", run_id, "--target", "standalone")
        if status["status"]["phase"] == "finished":
            terminal = status["status"]["terminalResult"]
            if sys.platform == "linux" and os.geteuid() == 0:
                assert terminal["status"] == "succeeded", status
            else:
                # Production hosted identities require privileged Linux containment. Admission,
                # storage and retries are portable; native-check also runs this exact test as root.
                assert terminal == {
                    "status": "failed",
                    "reason": "runtime_unavailable",
                }, status
            break
        assert time.monotonic() < deadline, status
        time.sleep(0.05)

    # Raw keyed retries preserve acceptance after edit/deletion and ignore replacement secrets.
    run_request = {
        "runId": str(uuid.UUID("019aa000-0000-7000-8000-000000000001")),
        "profile": {"name": "from-ui", "scope": "org"},
        "title": "profile retry",
        "initialInput": {"task": "retry"},
        "workspace": {"placement": "managed"},
        "environment": {"variables": {"PROFILE_TEST": "retained"}},
        "submissionKey": "standalone-profile-retry",
        "connections": {},
    }
    first = api("run", run_request)
    graph["root"]["name"] = "later-edit"
    graph_file.write_text(json.dumps(graph))
    set_profile("from-ui")
    assert cli(*launch_args) == launched
    # An edit can change preparation requirements, not just the frozen run's name.
    changed_graph = copy.deepcopy(graph)
    changed_graph["initialInput"]["fields"]["newRequired"] = {
        "required": True,
        "type": {"kind": "string"},
    }
    graph_file.write_text(json.dumps(changed_graph))
    set_profile("from-ui")
    assert cli(*launch_args) == launched
    run_request["profile"]["scope"] = "user"
    assert api("run", run_request) == first
    run_request["connections"] = {"replacement": {"UNUSED": "replacement-secret"}}
    run_request["githubToken"] = "replacement-secret"
    run_request["runId"] = "019aa000-0000-7000-8000-000000000002"
    assert api("run", run_request) == first
    cli("profile", "remove", "from-ui", "--target", "standalone", "--scope", "org")
    assert request("/ui/api/profiles")["profiles"] == []
    assert cli(*launch_args) == launched
    server.terminate()
    server.wait(timeout=15)
    server = start_server()
    wait_server()
    assert cli(*launch_args) == launched
    # A key cannot quietly select a different profile, even after the original was deleted.
    different_selection = list(launch_args)
    different_selection[different_selection.index("org:from-ui")] = "org:other"
    assert "different profile selection" in cli(*different_selection, ok=False)
    input_file.write_text(json.dumps({"task": "changed"}))
    assert "conflict" in cli(*launch_args, ok=False).lower()
    input_file.write_text(json.dumps({"task": "profile acceptance"}))
    assert cli(*launch_args) == launched
    run_request["profile"].pop("scope")
    assert api("run", run_request) == first
    retained = request("/ui/api/runs/" + first["runId"])
    assert retained["graph"]["root"]["name"] == "edited", retained
    assert retained["initialInput"] == {"task": "retry"}
    with sqlite3.connect(
        (root / "target-store/runs.sqlite3").resolve().as_uri() + "?mode=ro", uri=True
    ) as ledger:
        stored = json.loads(
            ledger.execute(
                "SELECT stored_json FROM v2_runs WHERE submission_key = ?",
                ("standalone-profile-retry",),
            ).fetchone()[0]
        )
    assert stored["admitted"]["environment"]["variables"]["PROFILE_TEST"] == "retained"
    run_request["initialInput"] = {"task": "changed"}
    api("run", run_request, status=409)
    check_refused_profile_upload_cleanup(graph, runtime)
    # A catalog larger than the list bound must not block a qualified named run. Populate
    # through the existing API so this control respects store validation and locking.
    graph_file.write_text(json.dumps(graph))
    set_profile("named-in-large-catalog")
    for index in range(600):
        api(
            "set",
            {
                "name": f"catalog-{index:04d}-" + "x" * 50,
                "graph": graph,
                "runtime": runtime,
            },
        )
    api("list", {}, status=400)
    large_args = list(launch_args)
    large_args[large_args.index("org:from-ui")] = "org:named-in-large-catalog"
    large_args[large_args.index("standalone-cli-retry")] = "large-catalog-run"
    assert cli(*large_args)["runId"] != run_id
    print("standalone profile CLI/UI acceptance passed")
finally:
    server.terminate()
    try:
        server.wait(timeout=15)
    except subprocess.TimeoutExpired:
        server.kill()
        server.wait(timeout=5)
    if server.returncode not in (0, -15):
        log.seek(0)
        print(log.read(), file=sys.stderr)
    log.close()
