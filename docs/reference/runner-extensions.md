---
description: 'Implement runner-local credentials, per-attempt HTTPS proxying, managed MCP, file staging and history over a registered target connection.'
---

# Registered runner extensions

These extensions use the [registered target protocol](registered-target-protocol.md).
Advertise only what the runner can enforce. Reject incompatible submissions before
starting work. On a retry, check for an existing receipt before consulting live
credentials or temporary files.

## Credential selection

Resolve each connection key once per attempt.

- An entry in the request's `connections` maps field names to strings, such as
  `{"github":{"GH_TOKEN":"…"}}`. Require the exact set of fields the submission
  requests for that key. Values can include opaque proxy handles. Pass them unchanged
  to the steps that declared them.
- For an omitted key, read the fields advertised in `connectionFields` from the
  runner's credential store. Fail if a required field is missing. Never mix accounts
  to fill one key.

An agent without a declared provider credential can use a matching login from
`nativeProviders`. An explicit credential takes precedence. Keep secret values out
of the stored submission, receipts and logs.

`"checkoutConnection":"github"` selects the runner's `github.GH_TOKEN` for the
primary HTTPS checkout on github.com only. Reject other keys, another source
connection, `githubToken`, `gitCredentials`, `connectionResolver` or a proxy grant
covering github.com in that request. A separate agent declaration is necessary
for GitHub API access.

## HTTPS credential proxy

With `upstreamProxy: true`, a submission can carry this top-level field.

```json
{
  "upstreamProxy": {
    "grant": "example-grant-for-this-attempt-only",
    "hosts": ["api.github.com", "github.com"]
  }
}
```

Route HTTPS to the listed hostnames on port 443 through the gateway. Compare
exact names ignoring case and a trailing dot. For other destinations, retain the
runner's network policy. A grant controls credential use and cannot enforce a
network allowlist on the machine.

Use the registration origin and the request's `runId` for both requests below.
Send these headers only to that origin. Never follow redirects or give either
secret to a child process. The gateway checks the runner token and a
grant of 32 to 128 bytes on each request.

```http
Authorization: Bearer <runner token>
X-Zeroshot-Proxy: <grant>
```

Before acceptance, send `GET /api/v1/registered-targets/proxy/{runId}/ca` over HTTPS.
Require HTTP 200 and a valid PEM CA certificate (at most 1 MiB). Add the CA
to the attempt's trust bundle. The proxy terminates TLS for protected hosts
and replaces handles in authorized requests.

For each protected connection open a separate WebSocket at
`wss://<origin-host>/api/v1/registered-targets/proxy/{runId}`. Send this
clean HTTP request as binary bytes, with CRLF line endings and a final blank
line. Strip any local proxy credentials.

```http
CONNECT github.com:443 HTTP/1.1
Host: github.com:443

```

Expect a binary HTTP/1.1 200 response head. Relay that response to the local
client and forward TLS bytes in both directions until either side closes.
Each binary message carries up to 65,536 bytes without a stream header.
The gateway allows 10 seconds and 128 KiB for CONNECT. A denial can close
the socket without a response. Never retry a protected host over a direct connection.

For example, set `HTTPS_PROXY=http://user:password@127.0.0.1:PORT` for Git,
using a random attempt-local password. Point `GIT_SSL_CAINFO` at the combined
trust bundle. Authenticate local CONNECT requests before opening the relay.

Keep the grant and proxy listener private to the attempt. A new control connection
can close existing tunnels. Open fresh sockets for new requests while authorization
lasts. Tear down the listener and remove temporary trust material when execution ends.

## Managed MCP

`managedMcp` requires `upstreamProxy`. Include the supported harnesses in
[managed MCP discovery](target-runtime.md#managed-mcp). For an agent whose runtime
declares `"mcp":{"docs":["read"]}`, the gateway includes a binding like this
in `upstreamProxy.mcp` and lists `docs.example.org` in `hosts`.

```json
{
  "taskId": "0192af4c-7b8c-744f-92d3-21cfaa1bc673",
  "requirements": { "worker": { "docs": ["read"] } },
  "servers": {
    "docs": {
      "url": "https://docs.example.org/mcp",
      "handle": "zs_credential_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "tools": ["read", "write"]
    }
  }
}
```

Require `taskId == runId` and exact agreement with every nonempty node selection
in the expanded runtime. Require one server per referenced key, no extras and a
nonempty catalog of distinct [tool names](runtime-plan.md#mcp-servers-and-tools).
Reject missing tools, ambiguous names or unsupported filtering. Here `worker` can
see only `read`. Apply each selection separately, including the wildcard `"*"`.

Require an HTTPS URL on port 443 at a listed host (up to 8,192 bytes). Reject user
info, fragments, backslashes, tabs, line breaks and `${` interpolation.
Send `Authorization: Bearer <handle>` through the proxy only to that exact URL,
including path and query, for Streamable HTTP GET, POST or DELETE.
A handle starts with `zs_credential_` followed by 43 ASCII letters, digits,
underscores or hyphens. Discard bindings at the end of the attempt.

## File delivery

`runWorkspaces` accepts [managed workspaces](target-runtime.md#file-workspaces)
without Git. Two independent capabilities determine which files a submission can use.

| Capability   | Permitted source                                                                |
| ------------ | ------------------------------------------------------------------------------- |
| `files`      | Named entries in the runner's org library, outside the reserved staging prefix. |
| `fileInputs` | Temporary copies the gateway uploads before submission. Works with Git too.     |

Both `fileInputs` and `answerFiles` can open the restricted staging route.
The latter permits file answers even on runners without initial file support. Inside a normal reverse stream accept
`POST /native-v2/files` with the [file tree framing and limits](target-files.md#transport-and-host-contract).
Permit only `replace` and `remove` in org scope under
`.zeroshot-staging/{runId}/{index}/{basename}`. Require a canonical UUIDv7, a
nonnegative decimal index without leading zeros and one portable filename.
Use at most 128 ASCII letters, digits, spaces or `._-` per component (1024 bytes
per path). Reject surrounding spaces, trailing periods, `.`, `..` and reserved
Windows device names. Return HTTP 401 for unauthorized operations and HTTP 400
for malformed trees.

For a three-byte file containing `abc`, prepend the four-byte big-endian length
149 to these UTF-8 metadata bytes, excluding the newline.

```text
{"action":"replace","address":{"scope":{"kind":"org"},"path":".zeroshot-staging/0192af4c-7b8c-744f-92d3-21cfaa1bc673/0/data"},"operation":"upload-1"}
```

Append `OEFILES1`, a big-endian u32 of 40, the header
`{"kind":"file","path":"","byteLength":3}`, the three bytes, their raw SHA-256
digest and a zero u32. Validate the entire 244-byte body before replacing.
Return HTTP 200 with `Content-Type: application/json` and at most 4 KiB of JSON.
Echo the address and operation, replacing `"action":"replace"` with `"kind":"replaced"`.
A remove request contains only `"action":"remove"` and `address`, with no tree.
Reply with `{"kind":"removed","removed":true}` or set `removed` to `false` if already absent.

A workspace seed uses `{"address":…,"member":""}`. A filepath in
`submission.initialInput` wraps that selection in `{"kind":"target","selection":…}`.
Require the staging run ID to match the request and the member to be empty.
Pin accepted bytes independently before acknowledging submission. The gateway
can remove transfers immediately or upload the same bytes with a fresh operation
after a busy refusal. Serialize cleanup with acceptance. Reclaim abandoned staging
on reconnect and the attempt's staging on teardown, preserving accepted pins.

## Run history

With `history: true`, serve two JSON POSTs over the same tunnel. Both take a
canonical UUIDv7 `runId`. Limit requests to 4 KiB and HTTP 200 responses to 8 MiB.
History positions are `v2:` followed by a decimal event count starting at `v2:0`.
Use these positions directly here, even when the watch API wraps them in `r5`.

### Definition

`POST /native-v2/history/definition` takes `{"runId":"…"}`. To construct the
response, start with the fields below and **add** `title`, `graph`, `initialInput`
and the resolved `runtime` from the accepted submission (include `"size":"host"`
on a single host). For Git, add `source` with `repository`, `branch` and the
checked-out `revision`. For a Git-free run include the resolved `workspace`.
Never include connection material. Include saved `profileName` or `environmentName`
only on request with `X-Zeroshot-Run-Launch-Names: openengine.run-launch-names/v1`.

```json
{
  "version": 1,
  "projectionVersion": 1,
  "runId": "0192af4c-7b8c-744f-92d3-21cfaa1bc673",
  "createdAt": null,
  "phase": "finished",
  "cursor": "v2:1",
  "terminal": { "status": "succeeded", "output": null },
  "metadata": {},
  "suspendRequested": false,
  "historyAvailable": true,
  "history": { "initialCursor": "v2:0", "cursor": "v2:1", "complete": true, "limitations": [] },
  "observation": { "state": "complete" }
}
```

Set `createdAt` to Unix milliseconds when known. The phase is `admitted`,
`running`, `stopping`, `suspended` or `finished`. Until finished, `terminal` is
null. Both cursors identify the same head. Observation describes availability
separately (`active`, `collecting`, `complete`, `incomplete`, `expired` or
`unavailable`, with optional `code`).

### Event pages

`POST /native-v2/history/page` takes `{"runId":"…","after":"v2:0"}`. Omitted or
null `after` starts at zero. Return up to 256 consecutive events strictly after
that position. Optional `recordedAt` is nondecreasing Unix milliseconds.

```json
{
  "events": [
    {
      "cursor": "v2:1",
      "event": { "kind": "terminal", "result": { "status": "succeeded", "output": null } }
    }
  ],
  "nextCursor": "v2:1",
  "headCursor": "v2:1",
  "complete": true,
  "finished": true,
  "observation": { "state": "complete" }
}
```

`nextCursor` is the last delivered position, or `after` for an empty page at
the head. Set `complete` when `nextCursor` equals `headCursor`. A live run can
be caught up (`complete: true`) while still running (`finished: false`).

Examples of earlier events are `{"kind":"run_started"}` and
`{"kind":"safe_log","execution":null,"timestamp":1730000000000,"stream":"system","line":"Ready"}`.
Use decimal strings for execution IDs. Preserve the position of a private record
with `{"kind":"private_record"}`. Exclude credentials, private control data and
unredacted provider output.

Use the same `code` and `message` problem format as submission. Return HTTP 404
`run_not_found` for an unknown run, 400 `invalid_cursor` for malformed or future
positions, 409 `history_gap` for missing events and 503 `history_unavailable` when
the store cannot be read.

## Publication reads

Expose `POST /native-v2/registered-publications/v1` only on authenticated reverse
streams. Use `PublicationRead` for the JSON request. The key pairs a physical
producer with the exact question ID or a null request for the final output.
The response body is private binary data.

- `manifest` returns UTF-8 JSON for the immutable `PublicationManifest`. Each
  field names a portable basename and the full ordered native tree index.
- `read` selects a field, byte offset and a length up to 1 MiB in the captured
  tree. Offsets include framing. Return exactly the requested bytes.
- `imported` confirms a completed platform import using the SHA-256 of the
  serialized manifest. Delete only the matching private staging bytes. Retain
  the receipt for idempotent replay.

Record a complete capture before exposing the corresponding question or success.
In runner mode keep it readable independently of workspace and checkpoint cleanup.
Never expose the worker filesystem, arbitrary library names or local disk paths.

## Registered workflow control

An authenticated reverse target advertises `extensions.registeredWorkflows`
version 1 through discovery. The v1 WebSocket greeting stays compatible with
existing gateways. Each connection supplies a new offer. The booleans
`requestAsk`, `requestInbox`, `wait`, `answerFiles` and `platformCli` identify
supported services. An optional `artifactStorage` value selects `runner` or
`platform`. Authenticated CLI access also requires upstream proxy support and
the environment owner's permission.

Use `POST /native-v2/registered-recovery/v1` on the authenticated reverse stream.
Use the public root for `runId` and the physical attempt for `part`. Keep every
occurrence ID and the contiguous applied sequence across restarts.

1. Use `activate` once the gateway owns the current attempt. Repeating it is safe.
   Poll `workflow` for the physical cursor, full set of holds, Inbox frontier and
   applied sequence. For a pending entry send `stamp` with its occurrence and the
   gateway's durable millisecond timestamp. Retry with that same stamp.
2. Send ordered `decide` batches to a running attempt. Each accepted effect and
   its sequence belong in the same ledger append. Retry from the first
   unacknowledged entry. Preserve original answer attribution and timestamps.
3. Report `parked` only after the final snapshot is durable and the worker has
   surrendered its slot. A disconnected transport alone cannot prove this.
4. Restore with `wake`, naming the previous attempt, a fixed successor, the
   exact saved cursor, new credentials and outstanding decisions. Keep the
   graph stopped until the gateway has verified the successor and calls
   `activate`. An unknown reply requires inspection before retrying. Return
   `workspaceGone` if the retained state was discarded.

The runner chooses how long to retain a workspace. A retained artifact can
outlive the attempt that published it. Carry its original producer identity
forward when a parallel branch resumes.
