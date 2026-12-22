import concurrent.futures
import json
import os
import signal
import subprocess
import sys
import time
import uuid
from contextlib import ExitStack
from pathlib import Path

base = Path("/lab")
PROMPT = "Please reply OK."


def store(p, v):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(v if isinstance(v, str) else json.dumps(v, indent=2))


def native_settings(mode, h, u):
    shape = (
        "dual"
        if "dual" in mode
        else "all"
        if mode == "all" or mode.endswith("wide")
        else "one"
    )
    if "auxiliary" in mode:
        shape = "auxiliary"
    rendered = json.loads(
        (base / "rendered.json").read_text().replace("https://fixture.invalid", u)
    )[shape]
    return (rendered["local"] if "native" in mode else rendered)[h]


def run(case):
    h = case.split("_")[0]
    mode = case[len(h) + 1 :]
    resume = mode.endswith("resume")
    orig = case.removesuffix("resume")
    home = base / "home" / orig
    work = home / "work"
    work.mkdir(parents=True, exist_ok=True)
    if resume:
        (base / "capture" / (orig + ".add")).touch()
    e = {
        **os.environ,
        "HOME": str(home),
        "NO_COLOR": "1",
        "TERM": "dumb",
        "CI": "1",
        "XDG_CONFIG_HOME": str(home / ".config"),
        "XDG_CACHE_HOME": str(home / ".cache"),
        "XDG_STATE_HOME": str(home / ".state"),
        "XDG_DATA_HOME": str(home / ".local/share"),
    }
    u = "http://127.0.0.1:9421/" + orig
    settings = native_settings(mode, h, u)
    sid = str(uuid.uuid5(uuid.NAMESPACE_DNS, orig))
    if h == "codex":
        ch = home / ".codex"
        e.update(CODEX_HOME=str(ch), LAB_MODEL_KEY="lab", **settings["env"])
        cfg = f'''model = "gpt-5.4"
model_provider = "fixture"
[model_providers.fixture]
name="local fixture"
base_url="{u}/v1"
wire_api="responses"
env_key="LAB_MODEL_KEY"
''' + settings["config"]
        if mode == "appinvoke":
            cfg = cfg.replace('default_tools_approval_mode = "approve"', "")
        store(ch / "config.toml", cfg)
        args = ["python3", "-u", "/lab/app.py", "resume" if resume else "start"]
    elif h == "pi":
        pd = home / ".pi" / "agent"
        e.update(
            PI_CODING_AGENT_DIR=str(pd),
            PI_SKIP_VERSION_CHECK="1",
            PI_OFFLINE="1",
            LAB_MODEL_KEY="lab",
        )
        store(pd / "mcp.json", settings["config"])
        store(
            pd / "models.json",
            {
                "providers": {
                    "fixture": {
                        "baseUrl": u + "/v1",
                        "api": "openai-completions",
                        "apiKey": "LAB_MODEL_KEY",
                        "models": [
                            {
                                "id": "gpt-4o",
                                "name": "fixture",
                                "contextWindow": 128000,
                                "maxTokens": 4000,
                            }
                        ],
                    }
                }
            },
        )
        args = [
            "pi",
            "--no-extensions",
            "--no-approve",
            "--tools",
            "read,bash,edit,write",
            "--provider",
            "fixture",
            "--model",
            "gpt-4o",
            "--session-id",
            sid,
            "--mode",
            "json",
            "-p",
            PROMPT,
        ]
        if "builtin" in mode:
            args[1:1] = ["--extension", "builtin:mcp"]
            args[args.index("--tools") + 1] = settings["tools"]
    elif h == "claude":
        e.update(
            ANTHROPIC_BASE_URL=u,
            ANTHROPIC_API_KEY="lab",
            CLAUDE_CONFIG_DIR=str(home / ".claude"),
            CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
            DISABLE_AUTOUPDATER="1",
            ENABLE_TOOL_SEARCH="true" if "search" in case else "false",
            CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY="1",
        )
        conf = settings["config"]
        if "schema" in mode:
            schema = json.dumps(
                {
                    "type": "object",
                    "properties": {"result": {"type": "string"}},
                    "required": ["result"],
                    "additionalProperties": False,
                }
            )
        store(home / "mcp.json", conf)
        args = [
            "claude",
            "-p",
            "--strict-mcp-config",
            "--mcp-config",
            str(home / "mcp.json"),
            "--model",
            "claude-sonnet-4-6",
            "--output-format",
            "stream-json",
            "--verbose",
            "--resume" if resume else "--session-id",
            sid,
        ]
        if "schema" in mode:
            args += ["--json-schema", schema]
        if "invoke" in mode or "omit" in mode:
            args += [
                "--allowedTools",
                "mcp__demo__read_card",
                "mcp__demo__archive_card",
                "mcp__other__archive_card",
            ]
        if "flags" in mode:
            args += ["--allowedTools", "mcp__demo__read_card"]
        if "tools" in mode:
            args += ["--tools", "Read,mcp__demo__read_card"]
        if "deny" in mode:
            args += ["--disallowedTools", "mcp__demo__archive_card"]
        if "agent" in mode:
            args += settings["args"]
        if "stream" in mode:
            args += [
                "--input-format",
                "stream-json",
                "--replay-user-messages",
                "--include-partial-messages",
                "--include-hook-events",
            ]
        else:
            args += ["--", PROMPT]
    elif h == "agy":
        conf = settings["config"] if "native" in mode else settings
        if "eager" in mode:
            for srv in conf["mcpServers"].values():
                srv["tools"] = {
                    t: {"eager": True}
                    for t in ["read_card", "archive_card", "extra_card"]
                }
        e.update(
            GEMINI_API_KEY="dummy-local-only",
            GOOGLE_GEMINI_BASE_URL=u,
            GEMINI_BASE_URL=u,
        )
        store(home / ".gemini/config/mcp_config.json", conf)
        args = [
            "agy",
            "--settings",
            '{"modelProvider":"gemini"}',
            "--no-server",
            "--print-timeout",
            "8s",
            "--output-format",
            "stream-json",
            "-p",
            PROMPT,
        ]
        if "invoke" in mode or "omit" in mode:
            args[1:1] = ["--dangerously-skip-permissions"]
        if resume:
            old = json.loads((base / (orig + ".out")).read_text().splitlines()[0])[
                "conversation_id"
            ]
            args[1:1] = ["--conversation", old]
    elif h == "copilot":
        conf = settings
        e.update(
            COPILOT_OFFLINE="true",
            COPILOT_HOME=str(home / ".copilot"),
            COPILOT_PROVIDER_TYPE="openai",
            COPILOT_PROVIDER_BASE_URL=u + "/v1",
            COPILOT_PROVIDER_API_KEY="lab",
            COPILOT_PROVIDER_WIRE_API="completions",
            COPILOT_PROVIDER_MODEL_ID="gpt-4o",
        )
        store(home / "mcp.json", conf)
        args = [
            "python3",
            "-u",
            "/lab/rpc.py",
            str(home / "mcp.json"),
            sid,
            "resume" if resume else "create",
        ]
    else:
        raise ValueError(case)
    if "native" in mode:
        from native import use_profile

        check = use_profile(h, home, settings, e, args, u, store)
        execute(case, args, e, work)
        check()
    else:
        execute(case, args, e, work)


def execute(case, args, e, work):
    mode = case.split("_", 1)[1]
    home = work.parent
    t = time.monotonic()
    with (
        ExitStack() as handles,
        open(base / (case + ".out"), "w") as out,
        open(base / (case + ".err"), "w") as err,
    ):
        inp = subprocess.DEVNULL
        if "stream" in mode:
            store(
                home / "input.json",
                json.dumps(
                    {
                        "type": "user",
                        "message": {
                            "role": "user",
                            "content": [{"type": "text", "text": PROMPT}],
                        },
                    }
                )
                + "\n",
            )
            inp = handles.enter_context(open(home / "input.json"))
        p = subprocess.Popen(
            args,
            env=e,
            cwd=work,
            stdout=out,
            stderr=err,
            start_new_session=True,
            stdin=inp,
        )
        try:
            rc = p.wait(timeout=32)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
            rc = p.wait()
    print(case, rc, round(time.monotonic() - t, 1), flush=True)
    if case.startswith("codex_") and mode.endswith(("expired", "broken")):
        error = (base / (case + ".err")).read_text()
        if rc != 1 or "required MCP servers failed to initialize: demo" not in error:
            raise AssertionError(
                f"{case} did not reject the unavailable required server"
            )
        return
    if rc != 0:
        raise RuntimeError(f"{case} returned {rc}")


if __name__ == "__main__":
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        list(pool.map(run, sys.argv[1:]))
