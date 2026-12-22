import json
import os
import subprocess
import sys
from pathlib import Path

p = subprocess.Popen(
    ["codex", "app-server", "--listen", "stdio://", *sys.argv[2:]],
    stdout=subprocess.PIPE,
    stdin=subprocess.PIPE,
    text=True,
)


def write(obj):
    print(json.dumps(obj), file=p.stdin, flush=True)


def request(n, method, params):
    write({"id": n, "method": method, "params": params})
    for line in p.stdout:
        msg = json.loads(line)
        if msg.get("id") == n:
            if "error" in msg:
                raise RuntimeError(msg["error"])
            print(method, str(msg["result"])[:160], flush=True)
            return msg["result"]
    raise RuntimeError("eof")


try:
    request(
        1,
        "initialize",
        {
            "clientInfo": {"name": "zeroshot", "version": "1.0.0"},
            "capabilities": {"experimentalApi": True},
        },
    )
    write({"method": "initialized", "params": {}})
    param = {"cwd": os.getcwd(), "approvalPolicy": "never", "model": "gpt-5.4"}
    sid = Path(os.environ["HOME"]) / "thread.id"
    if sys.argv[1] == "resume":
        param.update(threadId=sid.read_text(), excludeTurns=True)
    thread = request(2, "thread/" + sys.argv[1], param)["thread"]
    sid.write_text(thread["id"])
    request(
        3,
        "turn/start",
        {
            "threadId": thread["id"],
            "input": [{"type": "text", "text": "Please reply OK."}],
        },
    )
    for line in p.stdout:
        msg = json.loads(line)
        if msg.get("method") in ["turn/completed", "error"]:
            print(str(msg)[:350])
            break
finally:
    p.terminate()
