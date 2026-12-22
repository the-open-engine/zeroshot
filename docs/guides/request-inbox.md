---
description: 'Route ordinary child questions to their invoking run and wait for one request without blocking other branches.'
---

# Private child requests

An authenticated hosted run can launch an ordinary child with `--requests invoker`. Every
question from that direct child goes exclusively to the calling run's private inbox. Omit the
option to keep ordinary routing. Both inline graphs and saved profiles accept it:

```bash
zeroshot run --target platform --requests invoker --title "Investigate" \
  --graph child.graph.json --runtime-config child.runtime.json --input child.input.json --detach
zeroshot run --target platform --requests invoker --title "Investigate" \
  --profile org:investigator --input child.input.json --detach
```

These commands must execute inside the recipient run using its current attempt login. A shared
user, key, organization or Factory does not identify that run. The host derives the logical
recipient and preserves it over retries and recovery. Reuse the submission key after an ambiguous
launch. Changing routing or recipient conflicts with that launch's retry identity.

In Python, use `await client.run("Investigate", requests="invoker")` or
`await client.submit(RunRequest(..., requests="invoker"))` with `HostedTarget`. Local and direct
targets, stacks and Factory starts do not accept this launch option. A Factory supervisor can
launch ordinary children with it; the Factory's own questions keep their normal routing.

Private questions bypass human Inbox and notification destinations. Only the authenticated
recipient run with current authority can list, read, download attachments or answer them. There
is no fallback if it fails, disappears or loses access. Child deadlines still apply. Authorized
source-run history keeps question and answer text. Receipt of a question grants no additional
control over the child, and grandchildren do not inherit the route.
An accepted private answer identifies the immediate supervisor as `answeredBy.kind = "run"`.
Its `answeredBy.id` stays the same across attempts and continuations.

## Wait for a question

Use `builtin.request.inbox@1` as a verifier with `{"kind":"request"}` in the runtime plan. Its
input record permits only optional string `fromRunId`, the child's original logical run ID.
Omission matches any eligible child in the caller's own inbox. A valid but ineligible child ID
matches nothing. The verifier has one attempt, no instructions or artifacts, and this contract:

```json
{
  "kind": "verifier",
  "name": "receive",
  "worker": "builtin.request.inbox@1",
  "input": {
    "kind": "record",
    "fields": { "fromRunId": { "type": { "kind": "string" }, "required": false } }
  },
  "output": {
    "kind": "record",
    "fields": {
      "runId": { "type": { "kind": "string" }, "required": false },
      "requestId": { "type": { "kind": "string" }, "required": false }
    }
  },
  "signals": { "inbox": ["received", "timeout"] },
  "diagnostic": {
    "kind": "record",
    "fields": { "message": { "type": { "kind": "string" }, "required": true } }
  },
  "inputBindings": [],
  "writeBindings": [],
  "timeoutMs": 120000,
  "attempts": 1
}
```

`received` returns exactly `{"runId":"…","requestId":"…"}`. Use those IDs unchanged with
`zeroshot inbox show RUN_ID --request-id REQUEST_ID` and `zeroshot answer RUN_ID --request-id REQUEST_ID --input answer.json`
at the same target. `timeout` returns exactly `{}`. Route it explicitly; it contains no IDs.
`timeoutMs` defaults to seven days and permits positive integers up to thirty days. Child success
or failure alone does not complete the wait.

An eligible pending question completes the wait immediately. Each question can wake only one
occurrence. Specific-child waits take priority over unfiltered waits already registered, then
oldest first. Parallel branches, map items and loop visits have independent durable occurrences.
The selected question remains pending, readable and answerable until settled; waiting does not
answer it. Retrying or restoring preserves the selection.

Other branches continue while an inbox wait is parked. The host keeps the capsule warm for its
configured in-place period, normally fifteen minutes from that occurrence's original entry.
A long inbox deadline does not suspend immediately. Once all work is parked and no hold needs
warmth, the host can release the capsule and admit a continuation for a question or deadline.
Recovery preserves every outstanding wait, deadline and warm cutoff. Ordinary timer policy is
unchanged. Targets must advertise `extensions.request_inbox` with
`{"kind":"openengine.request-inbox/v1"}`; unsupported targets refuse the operation. Inbox waits
require workspace checkpoints.

## Continue a campaign after silence

The executable [campaign graph](../assets/request-inbox/campaign.graph.json) launches two children,
maps their logical IDs into `fromRunId`, and waits up to `120000` milliseconds per item. It routes
`received` to an agent that reads the selected `{runId, requestId}` from the parent's public
history and uses both IDs unchanged to show and answer that exact question. It routes `timeout`
to an agent that inspects that child's authorized status and history, records failure or silence, and
continues. Supply your agent settings in a uniform runtime file:

```bash
zeroshot run --target platform --title "Child campaign" \
  --graph docs/assets/request-inbox/campaign.graph.json \
  --uniform-runtime-config runtime.json \
  --input docs/assets/request-inbox/campaign.input.json --workspace --detach
```

The example creates real child runs and may create a saved child profile. Its launching agent
records those exact objects for cleanup. Change the task and target in the example input first.

Inbox recovery is independent of waiting. From the authorized recipient run, `zeroshot inbox`
lists unanswered questions, including those already selected by a wait. Show or answer a question
by its explicit IDs even if no wait is active. A settled question cannot wake another occurrence.
