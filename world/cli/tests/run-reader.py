"""Synthetic read-only CLI adapter for the standalone replay fixtures."""
import json
import os
import sys
from pathlib import Path

home = Path(os.environ["HOME"])
command, *args = sys.argv[1:]
if command == "list":
    print((home / "runs").read_text())
elif command == "history" and args == ["--help"]:
    print("history RUN [--definition] [--after CURSOR]")
elif command in ("status", "history"):
    run_id = args[0]
    run = next(r for r in json.loads((home / "runs").read_text())["runs"] if r["runId"] == run_id)
    if command == "status":
        print(json.dumps(run))
    elif "--definition" in args:
        print(json.dumps({"graph": {"root": {"kind": "succeed", "name": "done"}},
                          "createdAt": int(run_id[:12], 16)}))
    else:
        with (home / "history-calls").open("a") as calls:
            calls.write(run_id + "\n")
        evidence = home / ("terminal-" + run_id)
        events = json.loads(evidence.read_text()) if evidence.exists() else []
        print(json.dumps({"events": events, "nextCursor": "opaque-head", "complete": True}))
elif command == "checkpoints":
    print('{"checkpoints":[]}')
elif command == "logs":
    pass
else:
    sys.exit(1)
