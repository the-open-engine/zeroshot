---
description: 'Handle discovery, HTTP submission and OECP control on a registered runner, including lost replies and replay.'
---

# Target operations over the tunnel

Each [OPEN](registered-target-protocol.md#multiplex-byte-streams) carries one HTTP/1.1
connection to the **same** target. Handle one request and close, or upgrade that
connection to an inner WebSocket. A client may open a new stream for each operation.
Keep the ledger independent of streams and gateway origins.

A wrapper can pass the bytes to a private native target that implements these routes.
It must return the OPEN origin in session replies, restrict exposed routes and handle
registered-only features such as proxy grants itself if the target lacks them.
Never expose the inner unauthenticated listener to other clients.

## Discovery

For `GET /.well-known/zeroshot-native-v2` return HTTP 200 with JSON. This example
supports the Git submission below with checkpoints disabled.

```json
{
  "kind": "zeroshot.native-v2-target/v7",
  "authentication": "none",
  "audience": "controller",
  "runPath": "/native-v2/v6/run",
  "sessionPath": "/native-v2/oecp-session",
  "oecpPath": "/native-v2/oecp",
  "extensions": {
    "workspace_checkpoint_opt_out": { "kind": "openengine.workspace-checkpoint-opt-out/v1" }
  }
}
```

The outer socket authenticates the gateway and runner. Keep these paths relative to
the OPEN origin. Use UTF-8 JSON, `Content-Type: application/json` and an exact
`Content-Length` in bytes. The stock handler accepts up to 32 KiB of HTTP headers and
4 MiB of ordinary request body. It rejects transfer encoding. File transfers have
[separate rules](runner-extensions.md).

The greeting helps the gateway choose a runner. Discovery tells its native client
which requests the target accepts. Keep the two consistent. For example, with
`runWorkspaces: true` include `"run_workspaces":{"kind":"openengine.run-workspaces/v1"}`
in `extensions`. Other markers include `git_transport` for generic Git credentials,
`script_bindings` for script steps, `node_runtime_lanes` for per-node providers and
`deferred_provider_access` for runner-side provider selection. These markers,
`decision_models`, `postmortem_runtime`, `workspace_checkpoints` and `run_launch_names`
use `{"kind":"openengine.NAME/v1"}` with underscores in NAME replaced by hyphens.
For `runtime_harnesses` add a `lanes` array to the marker, for example
`[{"harness":"codex","provider":"openai"}]`. Advertise [staged transfers](runner-extensions.md#file-delivery)
with `fileInputs` in the greeting. Omit `extensions.files` on a registered connection.
See [target runtime](target-runtime.md) for feature-specific requirements.

## Submit one attempt

`POST /native-v2/v6/run` creates work. Use the gateway's canonical UUIDv7 `runId`.
This smoke test checks out a repository and finishes without a model call. Replace
the sample repository and revision with an accessible pair. A protected checkout
can require the [credential proxy](runner-extensions.md#https-credential-proxy).

```json
{
  "runId": "0192af4c-7b8c-744f-92d3-21cfaa1bc673",
  "connections": {},
  "submission": {
    "submissionKey": "example-1",
    "title": "Checkout check",
    "source": {
      "repository": "example/project",
      "branch": "main",
      "revision": "0123456789abcdef0123456789abcdef01234567"
    },
    "graph": {
      "profile": "openengine.graph.full/v1",
      "initialInput": { "kind": "null" },
      "policy": { "policy": "policy.native-v2@1", "default": "deny" },
      "root": { "kind": "succeed", "name": "done", "output": { "kind": "null" }, "bindings": [] }
    },
    "initialInput": null,
    "runtime": {
      "harness": "codex",
      "provider": "openai",
      "nodes": {},
      "workspaceCheckpoints": false,
      "activeMemory": { "graph": false, "repository": false },
      "globalAgents": { "postmortem": { "enabled": false } }
    }
  }
}
```

Use `$defs.RunSubmission` in the [protocol schema](cluster/api.md#machine-readable-definitions)
for the immutable `submission`. A bare `owner/repo` without `source.remote` selects
`https://github.com/owner/repo.git`. Check out the exact revision. `connections` maps
connection names to objects of string fields. Keep secrets separate from replay
identity. The remaining envelope fields are optional.

| Field                                    | Meaning                                                                                                   |
| ---------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| `checkoutConnection`, `upstreamProxy`    | [Local checkout or scoped proxy](runner-extensions.md).                                                   |
| `githubToken`, `githubTokenCheckoutOnly` | Opaque GitHub credential and boolean (default false). When true, restrict it to the primary checkout.     |
| `gitCredentials`                         | `$defs.GitTransportCredentials` for generic Git transport.                                                |
| `commitIdentity`, `commitCoAuthor`       | Objects with `name` and `email` for delivery commits and co-author attribution.                           |
| `connectionResolver`, `requests`         | Require separate hosted authority. Do not accept private hosted instructions on the registered interface. |

### Lost replies

Serialize admission by `submission.submissionKey`. Compare the original typed
`submission` excluding `profileName` and `environmentName`, before resolving
credentials or files. A matching retry returns the first `runId` even if the caller
offers a new one. Persist the accepted identity and receipt before acknowledging
or starting irreversible work. Finish admission even if the transport drops.
Check replay **before** capacity or temporary credentials. Return HTTP 200 with
the original receipt for matching retries, even when the slot is now busy.

```json
{ "runId": "0192af4c-7b8c-744f-92d3-21cfaa1bc673" }
```

Errors are JSON objects, e.g. `{"code":"target.busy","message":"No free slot"}`.
Keep messages free of secrets. Only the first two status and code pairs below
tell the gateway that the runner declined this attempt before admission.

| HTTP      | Code                                     | Meaning                                                                                       |
| --------- | ---------------------------------------- | --------------------------------------------------------------------------------------------- |
| 409       | `target.busy`                            | No acceptance. The gateway can queue the attempt again.                                       |
| 400       | `run.rejected`                           | Definitive refusal before acceptance.                                                         |
| 409       | `request.conflict`                       | A key or identity conflicts with prior work. Never start a second copy.                       |
| 400 / 503 | `request.invalid` / `target.unavailable` | Malformed request or unavailable target. Neither proves the outcome of an earlier submission. |

A lost or mismatched receipt leaves the outcome unknown. The gateway queries
`run/status` using the original ID. Return `NOT_FOUND` only when the ledger can
confirm absence. Only an unconfirmed start that remains eligible may retry with
the original key and frozen submission. Missing previously accepted work is a loss.
An inaccessible ledger calls for an error, never an empty replacement.

## Observe and control

1. Accept `POST /native-v2/oecp-session` with `{}` for listing or
   `{"runId":"0192af4c-7b8c-744f-92d3-21cfaa1bc673"}` for one run. For OPEN origin
   `http://127.0.0.1:8080` return HTTP 200 and
   `{"endpoint":"ws://127.0.0.1:8080/native-v2/oecp"}`. Omit bearer credentials.
2. On another stream accept the WebSocket upgrade at `GET /native-v2/oecp`.
   Tunnel the entire handshake and WebSocket frames in DATA. The gateway is the
   inner WebSocket client and masks its frames. The runner is the inner server.
3. Exchange one JSON-RPC object per inner **text** message. Initialize each connection
   before operations. The following transcript shows an empty target.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"openengine.cluster/v6"}}
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"openengine.cluster/v6","capabilities":{"graphProfiles":["openengine.graph.full/v1"],"logs":true,"agentAttach":true},"status":{"phase":"empty","observedGeneration":null,"currentRunId":null,"atCursor":null}}}
{"jsonrpc":"2.0","id":2,"method":"run/list","params":{}}
{"jsonrpc":"2.0","id":2,"result":{"runs":[]}}
{"jsonrpc":"2.0","id":3,"method":"run/status","params":{"runId":"0192af4c-7b8c-744f-92d3-21cfaa1bc673"}}
{"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"run was not found","data":{"code":"NOT_FOUND"}}}
```

Implement [OECP methods and results](cluster/api.md) and the
[WebSocket binding](cluster/data-plane.md). Use `run/status` for authoritative state,
`run/force` for an explicit stop, and `run/watch`, `run/logs` and `run/attach` for
[subscriptions](cluster/api.md#generic-subscription-framing).
A stop request alone cannot establish termination. Report the final result through
`run/status`, including after reconnect. A confirmed forced stop can return
`{"status":"failed","reason":"forced"}` as the terminal result. Platform treats
suspension on a registered runner as failure. The controller owns subsequent attempts.

### Positions and replay

Clients treat positions as opaque. Runners generate them from a durable event
sequence shared by **watch and logs**. For a single attempt let `r` be the run ID,
`n` the decimal event sequence (unsigned 64-bit, no leading zeros), and `LP(s)`
the UTF-8 bytes of `s` prefixed by their eight-byte big-endian length.

```text
digest = SHA256(UTF8("zeroshot.run-position/v5") || LP(r) || LP(r) || LP("v2:" + n))
cursor = "r5." + n + "." + lowercase_hex(digest)
```

Both ID fields (root and ledger owner) equal `r` for the registered attempt.
Sequence 0 is the position **before** the first event. Number events from 1.
Here is the sample `run/status` result at sequence 1.

```json
{
  "runId": "0192af4c-7b8c-744f-92d3-21cfaa1bc673",
  "title": "Checkout check",
  "size": "host",
  "atCursor": "r5.1.49e89aa220cb2f33233384e02604dc76c622c5a6085fc38dead71ebd55767524",
  "status": { "phase": "finished", "terminalResult": { "status": "succeeded", "output": null } }
}
```

`size` is the target's size identifier. Verify the position against this run on
resume. For `run/watch` and `run/logs` return events strictly **after** `fromCursor`
in order, even on a fresh connection. Gaps between events of one kind are normal.
Use the same encoding for `atCursor` and each event's `cursor`. See `$defs.RunWatchEventNotification`
and `$defs.RunLogEventNotification` in the protocol schema.

As an interoperability check, generate two or more watch updates and two log
lines for one attempt. On each subscription, read the first event, disconnect
and resume on a new stream using that event's cursor. The next event must
have a strictly higher sequence, even after the attempt finishes.
