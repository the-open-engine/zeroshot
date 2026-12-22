"""Local black-box checks for the five pinned Zeroshot harnesses. No live APIs."""

import concurrent.futures
import json
import subprocess
from pathlib import Path

from run import run

expected = {
    "codex": "0.179.0",
    "claude": "2.1.353",
    "copilot": "1.0.129",
    "pi": "1.10.0",
    "agy": "1.6.1",
}


def version(h):
    output = subprocess.check_output(
        [h, "--version"], stderr=subprocess.STDOUT, timeout=30, text=True
    )
    if expected[h] not in output.splitlines()[0]:
        raise RuntimeError((h, output))


with concurrent.futures.ThreadPoolExecutor(5) as pool:
    list(pool.map(version, expected))
wide = [
    "codex_appwide",
    "claude_agentkeepwide",
    "copilot_rpcwide",
    "pi_noextbuiltinallowwide",
    "agy_eagerwide",
    "agy_all",
]
dual = [
    "codex_appdual",
    "claude_agentkeepdual",
    "copilot_rpcdual",
    "pi_noextbuiltinexactdual",
    "agy_eagerdual",
]
pairs = [
    "codex_appapprove",
    "claude_agentkeep",
    "copilot_rpc",
    "pi_noextbuiltinexact",
    "agy_eager",
    "agy_lazy",
]
native = [
    "codex_appnative",
    "claude_agentkeepnative",
    "copilot_rpcnative",
    "pi_native",
    "agy_eagernative",
]
wide += [name + "wide" for name in native]
dual += [name + "dual" for name in native]
pairs += native
extra = [
    "claude_flags",
    "claude_tools",
    "claude_deny",
    "claude_streamschema",
    "claude_streamschemaagentkeep",
    "claude_agentkeepsearchfindinvoke",
    "claude_agentkeepsearchfindomit",
    "pi_noext",
    "codex_appinvoke",
]


completed = []


def batch(cases):
    with concurrent.futures.ThreadPoolExecutor(5) as pool:
        list(pool.map(run, cases))
    completed.extend(cases)


batch(
    wide
    + [tag + "invoke" for tag in dual]
    + extra
    + [x + y for x in pairs for y in ("invoke", "omit")]
)


def upstream(tag):
    return [
        json.loads(line)
        for line in Path("capture", tag + ".log").read_text().splitlines()
    ]


def capture(tag):
    rows = upstream(tag)
    files = sorted(
        Path("capture").glob(tag + "-*.json"), key=lambda p: int(p.stem.split("-")[-1])
    )
    req = [json.loads(x.read_text()) for x in files]
    return (
        [r for r in rows if r.get("rpc") == "tools/list"],
        [r for r in rows if r.get("rpc") == "tools/call"],
        [r for r in req if r.get("tools")],
    )


def catalog(b):
    names = []
    for t in b["tools"]:
        if t.get("type") == "namespace":
            names += [t["name"] + "__" + s["name"] for s in t["tools"]]
        elif "functionDeclarations" in t:
            names += [s["name"] for s in t["functionDeclarations"]]
        else:
            names.append(t.get("name", t.get("function", {}).get("name", "")))
    return names


def visible(req):
    names = catalog(req)
    res = []
    for srv in ["demo", "other"]:
        for tool in ["read_card", "archive_card", "extra_card"]:
            if any(
                x in names
                for x in [
                    "mcp__" + srv + "__" + tool,
                    "mcp_" + srv + "_" + tool,
                    srv + "-" + tool,
                ]
            ):
                res.append(srv + "/" + tool)
    if "call_mcp_tool" in names:
        text = req["systemInstruction"]["parts"][0]["text"]
        section = text.split("# demo\n")[-1].split("</mcp_servers>")[0]
        for tool in ["read_card", "archive_card", "extra_card"]:
            if tool in section.splitlines():
                res.append("demo/" + tool)
    return sorted(set(res))


def require(expr, name, info=""):
    if not expr:
        raise AssertionError((name, info))


def verify_list(tag, expected_counts):
    listed, calls, req = capture(tag)
    require(
        [x["advertised"] for x in listed] == expected_counts
        and all(x["auth"] for x in listed),
        tag,
        listed,
    )
    require(len(req) > 0, tag, "no model request")
    require("labtoken" not in str(req), tag, "proxy handle reached model request")
    return calls, req


def last_result(b):
    return str(b.get("messages", b.get("contents", b.get("input")))[-1])


both = ["demo/archive_card", "demo/read_card"]
one = ["demo/read_card"]
report = {
    "versions": expected,
    "scope": "Pinned native binaries, local and hosted settings, network-disabled container, loopback Streamable HTTP, scripted model responses and synthetic credentials. Fresh processes for resume.",
    "resume": {},
    "two_servers": {},
    "dispatch": {},
    "controls": {},
}
for tag in wide:
    _, req = verify_list(tag, [2])
    require(visible(req[0]) == both, tag, visible(req[0]))
for stem in dual:
    tag = stem + "invoke"
    calls, req = verify_list(tag, [2, 2])
    require(
        len(calls) == 1
        and calls[0]["path"].endswith("/other")
        and calls[0]["params"] == "archive_card"
        and calls[0]["auth"]
        and len(req) >= 2
        and Path("capture/nonce").read_text() in last_result(req[1]),
        tag,
        calls,
    )
    a = visible(req[0])
    require(a == one + ["other/archive_card"], tag, a)
    report["two_servers"][tag] = a
for stem in pairs:
    for suffix in ["invoke", "omit"]:
        tag = stem + suffix
        calls, req = verify_list(tag, [2])
        require(
            visible(req[0]) == one and "archive_card" not in str(req[0]),
            tag,
            visible(req[0]),
        )
        require(len(req) >= 2, tag, "missing return to model")
        result = last_result(req[1])
        if suffix == "invoke":
            require(
                len(calls) == 1
                and calls[0]["params"] == "read_card"
                and calls[0]["auth"]
                and Path("capture/nonce").read_text() in result,
                tag,
                result[:180],
            )
        else:
            require(
                not calls
                and "archive_card" in result
                and any(
                    s in result.lower()
                    for s in [
                        "unsupported call",
                        "no such tool",
                        "does not exist",
                        "not found",
                        "unknown tool",
                        "not enabled",
                    ]
                ),
                tag,
                result[:320],
            )
        report["dispatch"][tag] = {
            "first_turn": visible(req[0]),
            "forced_model_choice": "read_card"
            if suffix == "invoke"
            else "archive_card",
            "received_by_server": [c["params"] for c in calls],
            "confirmed_tool_result": suffix == "invoke",
            "confirmed_rejection": suffix == "omit",
        }
for tag in ["claude_flags", "claude_tools"]:
    _, req = verify_list(tag, [2])
    require(visible(req[0]) == both, tag)
    report["controls"][tag] = visible(req[0])
for t, match in [
    ("invoke", "tool_reference"),
    ("omit", "No matching deferred tools found"),
]:
    tag = "claude_agentkeepsearchfind" + t
    _, req = verify_list(tag, [2])
    require("archive_card" not in str(req[0]) and match in last_result(req[1]), tag)
    report["controls"][tag] = match
_, a = verify_list("claude_streamschema", [2])
_, b = verify_list("claude_streamschemaagentkeep", [2])
require(
    set(catalog(a[0])) - {"mcp__demo__archive_card"} == set(catalog(b[0]))
    and "StructuredOutput" in catalog(b[0]),
    "Claude structured output",
)
report["controls"]["claude_stream_schema"] = (
    "Matched baseline minus the excluded tool, including StructuredOutput"
)
ls, _, r = capture("pi_noext")
require(not ls and r and not visible(r[0]), "pi_noext")
report["controls"]["pi_noext"] = "No MCP without explicit builtin:mcp"
calls, r = verify_list("codex_appinvoke", [2])
require(not calls and "approval" in last_result(r[1]), "Codex approval")
report["controls"]["codex_no_approval"] = "Selected tool still required approval"
require(
    "permission event" in Path("copilot_rpcinvoke.out").read_text(),
    "copilot permission",
)
report["controls"]["copilot_permission"] = (
    "Host received MCP permission request and approved the selected tool once"
)
batch([t + "resume" for t in wide + ["claude_deny"]])
for tag in wide + ["claude_deny"]:
    calls, req = verify_list(tag, [2, 3])
    require(len(req) >= 2, tag)
    first, second = visible(req[0]), visible(req[-1])
    if tag == "claude_deny":
        require(
            first == one and second == ["demo/extra_card", "demo/read_card"],
            tag,
            (first, second),
        )
        report["controls"]["claude_deny"] = {"before": first, "after": second}
    else:
        history_only = "archive_card" in str(req[1])
        if history_only:
            require(
                tag in ("claude_agentkeepwide", "claude_agentkeepnativewide")
                and "archive_card" in str(req[1]["messages"][0])
                and "archive_card" not in str(req[1]["tools"]),
                tag,
                "unexpected old-name reference",
            )
        require(
            first == both
            and second == one
            and visible(req[1]) == one
            and "extra_card" not in str(req[1])
            and len(req) >= 3
            and not calls
            and "archive_card" in last_result(req[2])
            and any(
                part in last_result(req[2]).lower()
                for part in [
                    "unsupported call",
                    "no such tool",
                    "does not exist",
                    "not found",
                    "unknown tool",
                    "not enabled",
                ]
            ),
            tag,
            (first, second),
        )
        report["resume"][tag] = {
            "server_tool_counts": [2, 3],
            "old_name_in_prior_message": history_only,
            "excluded_call_after_resume": "rejected before upstream",
            "before": first,
            "after": second,
        }
# Characterize failure after a successful host preflight. Some native clients
# proceed with the remaining tools even when a configured server is unavailable.
failures = {
    stem + mode: status
    for stem in pairs
    if stem != "agy_lazy" and stem not in native
    for mode, status in (("expired", 401), ("broken", 503))
}
batch(failures)
report["startup_failures"] = {}
for tag, status in failures.items():
    responses = [r for r in upstream(tag) if "status" in r]
    listed, calls, req = capture(tag)
    require(
        responses and all(r["auth"] and r["status"] == status for r in responses), tag
    )
    require(not listed and not calls and "labtoken" not in str(req), tag)
    require(all(not visible(r) for r in req), tag, "unavailable tools were advertised")
    stopped = tag.startswith("codex_")
    require(stopped == (len(req) == 0), tag, "unexpected behavior on failed startup")
    report["startup_failures"][tag] = {
        "http_status": status,
        "model_contacted": bool(req),
        "unavailable_tools_advertised": False,
    }
for tag in ["pi_nativewide", "pi_nativeinvoke", "pi_nativeomit", "pi_nativedualinvoke"]:
    logs = upstream(tag)
    require(
        sum(1 for row in logs if row.get("refresh")) == (2 if "dual" in tag else 1), tag
    )
    _, _, requests = capture(tag)
    require(
        all("bash" not in catalog(req) and "read" in catalog(req) for req in requests),
        tag,
    )
    require(all("unselected" not in str(req) for req in requests), tag)
report["controls"]["native_pi"] = (
    "Refreshed the saved MCP token in Pi, kept the user's read-only built-ins, excluded an extension-registered server"
)
for stem in native:
    for suffix in ("wide", "invoke", "omit"):
        tag = stem + suffix
        contacts = {row["endpoint"] for row in upstream(tag) if "endpoint" in row}
        require(contacts == {"mcp"}, tag, "contacted an unselected MCP server")
report["controls"]["local_profiles"] = (
    "No requests to the omitted server, including during initialization and resume"
)
auxiliary = [name + "auxiliary" for name in native]
batch(auxiliary)
batch([name + "resume" for name in auxiliary])
for tag in auxiliary:
    listed, calls, requests = capture(tag)
    require(len(requests) >= 2, tag, "missing initial or resumed model request")
    require(not listed and not calls and all(not visible(r) for r in requests), tag)
    require(not any("endpoint" in r or r.get("refresh") for r in upstream(tag)), tag)
report["controls"]["auxiliary"] = "No native MCP contact on specialist start or resume"
report["invocations"] = {
    "local": sum("native" in name for name in completed),
    "hosted": sum("native" not in name for name in completed),
}
report["result"] = "PASS"
Path("results.json").write_text(json.dumps(report, indent=2) + "\n")
print("PASS")
