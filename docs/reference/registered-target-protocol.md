---
description: 'Implement v1 enrollment, capability advertisement and multiplexed native target streams over one outbound WebSocket.'
---

# Registered target protocol v1

A **runner** connects out to a **gateway**. The gateway opens byte streams back to the
runner and uses the existing [target operations](runner-operations.md) on each stream.
One socket can carry many streams. A running attempt can outlive all of them.

For the stock runner, use the [setup guide](../guides/registered-runners.md).
Implementers can start with the greeting below and add [optional services](runner-extensions.md)
only when the runner can honor them.

## Enroll once

An operator supplies the gateway origin, a single-use enrollment code and optionally
the expected registration UUID. An enrollment file contains just the code as UTF-8
text. Trim surrounding whitespace. Use HTTPS with certificate verification (HTTP only for
loopback development). Never follow redirects with credentials.

```http
POST /api/v1/registered-targets/enroll HTTP/1.1
Host: gateway.example
Authorization: Bearer ENROLLMENT_CODE
Content-Length: 0

```

Expect HTTP 200 and JSON. Treat both credentials as opaque secrets.

```json
{ "targetId": "0192af4c-7b8c-744f-92d3-21cfaa1bc673", "token": "RUNNER_TOKEN" }
```

Verify the UUID against the expected ID. Atomically persist the origin, ID and token
in private storage alongside the durable run ledger. Remove the code. A consumed,
expired or revoked code returns 401. Platform issues codes for 15 minutes. If the
reply was lost, request rotation instead of assuming the code still works.

Reuse this identity on restart. Never share it across machines or reopen an initialized
identity with an empty ledger. Rotation invalidates the previous token. Drain first,
repeat enrollment with the replacement code and check the same origin and ID before
replacing the token. Revocation requires a new registration.

## Connect and advertise

Open `wss://gateway.example/api/v1/registered-targets/connect` with
`Authorization: Bearer RUNNER_TOKEN` using a standard WebSocket upgrade. No subprotocol
is required. A 401 needs operator attention. After HTTP 101, send **one UTF-8 text
message within 10 seconds**. This complete example offers one Git execution slot.

```json
{
  "version": 1,
  "transport": { "maxStreams": 32, "receiveWindow": 16 },
  "capabilities": {
    "runnerVersion": "1.0",
    "os": "linux",
    "architecture": "x86_64",
    "cpu": 2,
    "slots": 1,
    "execution": true,
    "nativeLogin": false,
    "nativeProviders": [],
    "connections": [],
    "history": false,
    "checkpoints": false,
    "memory": false,
    "upstreamProxy": false,
    "enforcedEgress": false
  }
}
```

The gateway sends no greeting acknowledgment. It closes the socket on an invalid
greeting. Reject unknown fields in v1. Omit optional fields when talking to an older
peer that lacks them. The message limit is **65,541 bytes**, including the whole greeting.

### Field rules

All capability fields in the example are required. Report resources available to one
attempt. Omit unknown resource values. Names and metadata are public to the scheduler.

| Field                                                             | Wire value and meaning                                                                                                                                                         |
| ----------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `version`                                                         | Integer `1`. This versions the greeting independently of native discovery and OECP.                                                                                            |
| `transport`                                                       | Optional. Omit for 32 streams without credits. If present, `maxStreams` is required, integer ≥3. Optional `receiveWindow` is a positive integer in DATA messages.              |
| `runnerVersion`, `os`, `architecture`                             | Nonempty strings of at most 128 UTF-8 bytes each, without control characters. Same limits apply to entries in `nativeProviders` and `connections`.                             |
| `cpu`, `slots`, `execution`                                       | Logical CPUs (1–4,294,967,295), concurrent attempts (1–32,767), and literal `true`. Enforce the slot limit locally.                                                            |
| `memoryMiB`, `gpuCount`                                           | Optional integers, 1–9,007,199,254,740,991 MiB and 0–65,535 GPUs.                                                                                                              |
| `labels`                                                          | Optional object. Each name and value matches `[A-Za-z0-9._-]{1,64}`.                                                                                                           |
| `nativeLogin`, `nativeProviders`                                  | Boolean and list of available `harness/provider` logins, e.g. `["codex/openai"]`. Advertise only usable logins.                                                                |
| `connections`, `connectionFields`                                 | List of local keys and optional map from those keys to field names, e.g. `{"github":["GH_TOKEN"]}`. Field names match `[A-Za-z_][A-Za-z0-9_]{0,127}`. Never include secrets.   |
| `history`, `checkpoints`, `memory`                                | Booleans for target-held run history, workspace checkpoints and active memory. Status and stop remain available without history.                                               |
| `upstreamProxy`, `enforcedEgress`                                 | Booleans for handling proxy grants and enforcing network restrictions respectively. Proxy support alone supplies no network isolation.                                         |
| `contained`, `managedMcp`, `runWorkspaces`, `fileInputs`, `files` | Optional booleans, default `false`. Respectively declare contained execution, authenticated MCP through the proxy, Git-free workspaces, staged input and a local file library. |

Refresh capabilities by reconnecting. Native runners default to one execution slot.
Use [`--max-concurrent-runs`](target-runtime.md) to set the total. A slot is occupied
through attempt cleanup. The transport defaults to 32 streams and 16 credits per stream. Platform caps streams at 512 and reserves
`max(2, ceil(effective limit / 8))` for control. At 32, ordinary opens stop at 28
active streams. The runner needs to accept up to 32, including control traffic.

## Multiplex byte streams

One **binary WebSocket message** carries one frame. Reassemble WebSocket fragments
before decoding. Bytes 0–3 are the unsigned 32-bit stream ID in network order, byte 4
is the tag, and the remaining 0–65,536 bytes are the payload. No internal length prefix.

| Tag      | Sender  | Payload and action                                                                          |
| -------- | ------- | ------------------------------------------------------------------------------------------- |
| 1 OPEN   | Gateway | UTF-8 origin. Create a new stream. The first DATA can follow immediately.                   |
| 2 DATA   | Either  | 1–65,536 bytes. Append to that stream's byte sequence in order.                             |
| 3 CLOSE  | Either  | Empty. End both directions and release stream resources.                                    |
| 4 CREDIT | Runner  | Empty. Restore one gateway-to-runner DATA credit on this stream. Only with `receiveWindow`. |

The gateway assigns increasing IDs starting at 1, never reusing an ID on the socket.
IDs need not be contiguous. The origin is exactly `http://127.0.0.1:PORT` with a
canonical decimal port 1–65535. Reject anything else. **Never dial this origin.**
It belongs to the gateway. Use it to construct the [OECP session reply](runner-operations.md).
Route each stream to your own private target handler.

DATA boundaries have no HTTP or WebSocket meaning. A single message may contain the
end of the headers and part of a body. Keep streams independent. Send CLOSE on local
EOF, an open you cannot accept, or a stalled stream that has exhausted its buffer.
Ignore late data, closes and credits for retired IDs. On duplicate live OPEN,
unknown tag, wrong direction or malformed frame, drop the connection.

With `receiveWindow`, the gateway starts each stream with `min(receiveWindow, 16)`
credits. Each DATA message it sends spends one. Return one CREDIT **after** writing
that payload to the local stream. The gateway waits up to 30 seconds when sending
without available credit. An excess CREDIT closes that stream. A CREDIT on a live
stream without negotiation closes the socket. Keep the socket reader responsive.
Runner-to-gateway DATA uses no credits. Without the field, neither side sends CREDIT.

### Test vectors

Hex bytes below are the full WebSocket **payloads** for stream 42. The origin uses
port 8080. The two DATA frames demonstrate that even an HTTP method can split.

```text
gateway  00 00 00 2a 01 68 74 74 70 3a 2f 2f 31 32 37 2e 30 2e 30 2e 31 3a 38 30 38 30
gateway  00 00 00 2a 02 47 45
runner   00 00 00 2a 04
gateway  00 00 00 2a 02 54 20
runner   00 00 00 2a 04
runner   00 00 00 2a 03
```

A decoder delivers `GET ` once before the simulated close. Reject
`00 00 00 2a 03 00` (CLOSE with payload) and `00 00 00 2a` (missing tag).

## Disconnect and recover

Answer WebSocket Ping with Pong carrying the same bytes. The gateway pings every
10 seconds and disconnects on a tick after more than 35 seconds without an inbound
message. Another accepted connection for the same identity replaces the old one.

On socket loss discard streams and credits. Keep accepted attempts and receipts.
Reconnect with the stored token, send a fresh greeting and start with an empty stream
table. The stock runner doubles retry delays from 1 to 30 seconds and resets on
connection. A stream close or socket loss never means stop. Recover uncertain starts
by [run ID and submission key](runner-operations.md#lost-replies).

## Recovery on the original registration

A runner with durable workspaces can offer `extensions.registered_recovery.kind` equal
to `openengine.registered-recovery/v1` in target discovery on the authenticated tunnel.
The greeting and its checkpoint bit stay unchanged. Hosts that only capture checkpoints
can omit this extension.

Send `POST /native-v2/registered-recovery/v1` over the same tunnel. The request and reply
types are [RegisteredRecovery and RegisteredRecoveryReply](https://github.com/the-open-engine/zeroshot/blob/main/crates/openengine-cluster-protocol/src/native_v2_target/registered.rs).
Inspect uses the original run ID and returns the current execution ID, pending successor,
recovery eligibility and retention deadline in Unix milliseconds. Resume supplies that
current ID as `previous`, a fresh UUIDv7 as `successor` and the usual resume parameters.
Bind new credentials to that successor. Keep its ID stable for all retries. After a lost
reply inspect the original run and compare IDs before resending. A terminal predecessor
alone cannot confirm acceptance. Discard also requires the expected current ID.

The gateway must keep the request on the same registration. The runner owns history
and projects surviving events through the original public run. Execution IDs are private
routing data. Keep them out of user-facing links and logs.
