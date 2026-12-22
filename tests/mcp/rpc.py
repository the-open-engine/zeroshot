import json
import os
import subprocess
import sys
from pathlib import Path

fn, sid, action = sys.argv[1:]
p = subprocess.Popen(
    [
        "copilot",
        "--headless",
        "--stdio",
        "--no-auto-update",
        "--no-auto-login",
        "--disable-builtin-mcps",
        "--no-ask-user",
        "--sync-session",
        "off",
        "--log-level",
        "error",
    ],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
)


def write(obj):
    s = json.dumps(obj).encode()
    p.stdin.write(b"Content-Length: " + str(len(s)).encode() + b"\r\n\r\n" + s)
    p.stdin.flush()


def request(n, method, params):
    write({"jsonrpc": "2.0", "id": n, "method": method, "params": params})
    while True:
        ln = p.stdout.readline()
        if not ln:
            raise RuntimeError("eof")
        sz = int(ln.split(b":")[1])
        while p.stdout.readline().strip():
            pass
        obj = json.loads(p.stdout.read(sz))
        if obj.get("method") and "id" in obj:
            print("permission", str(obj)[:550])
            write(
                {
                    "jsonrpc": "2.0",
                    "id": obj["id"],
                    "result": {"kind": "denied-interactively-by-user"},
                }
            )
        elif obj.get("id") == n:
            print(method, str(obj)[:420])
            if "error" in obj:
                raise RuntimeError(obj["error"])
            return obj.get("result", {})
        elif (
            obj.get("params", {}).get("event", {}).get("type") == "permission.requested"
        ):
            data = obj["params"]["event"]["data"]
            print("permission event", str(data)[:680])
            req = data["permissionRequest"]
            ok = (
                req.get("kind") == "mcp"
                and (req.get("serverName"), req.get("toolName"))
                in {("demo", "demo-read_card"), ("other", "other-archive_card")}
                and not req.get("managedApprovalRequired")
                and not req.get("requestSandboxBypass")
                and data.get("approvalPolicy", {}).get("hostAutoApprovalAllowed", False)
            )
            write(
                {
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "session.permissions.handlePendingPermissionRequest",
                    "params": {
                        "sessionId": sid,
                        "requestId": data["requestId"],
                        "result": {"kind": "approve-once" if ok else "reject"},
                    },
                }
            )
        elif obj.get("params", {}).get("event", {}).get("type") in (
            "session.error",
            "session.idle",
        ):
            print(str(obj)[:540])


try:
    info = request(1, "connect", {"clientInfo": {"extensionName": "zeroshot"}})
    config = {
        "sessionId": sid,
        "workingDirectory": os.getcwd(),
        "requestPermission": True,
        "requestUserInput": False,
        "mcpServers": json.loads(Path(fn).read_text())["mcpServers"],
        "customAgents": [],
        "excludedTools": ["ask_user"],
        "enableConfigDiscovery": False,
        "enableFileHooks": False,
        "enableHostGitOperations": False,
        "enableSkills": False,
        "enableSessionTelemetry": False,
        "streaming": True,
        "envValueMode": "direct",
        "clientName": "zeroshot",
    }
    provider = {
        "type": "openai",
        "baseUrl": os.environ["COPILOT_PROVIDER_BASE_URL"],
        "apiKey": "lab",
        "wireApi": "completions",
    }
    if info["protocolVersion"] != 4:
        raise RuntimeError("managed MCP requires Copilot RPC v4")
    config.update(
        model="zeroshot/gpt-4o",
        inference={
            "providers": [dict(provider, name="zeroshot")],
            "models": [{"id": "gpt-4o", "provider": "zeroshot", "modelId": "gpt-4o"}],
        },
    )
    request(2, "session." + action, config)
    request(
        3,
        "session.send",
        {"sessionId": sid, "prompt": "Please reply OK.", "wait": True},
    )
    request(4, "session.destroy", {"sessionId": sid})
finally:
    p.terminate()
