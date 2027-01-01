---
description: 'RuntimePlan selects execution settings and supplies bindings for graph nodes. It names models and connection fields without containing secrets.'
---

# RuntimePlan

A `RuntimePlan` says how each executable node in a graph runs. It selects the run size and a default
harness and provider, and gives every `step` and `verifier` one binding. It contains model
identifiers and connection field names, never secret values.

[Runtimes and connections](../concepts/runtimes-and-connections.md) explains the concepts, and
[Build a review loop](../guides/review-loop.md) builds a complete plan for a custom graph. The Rust
types in `openengine-cluster-protocol` are authoritative; the
<a href="../cluster/schema.json#/$defs/RuntimePlan">generated protocol schema</a> is the
machine-readable contract.

The complete stored submission, including the compiled graph, runtime settings and initial input,
is limited to 2 MiB (2,097,152 bytes) of serialized UTF-8 JSON. Each node's start record, including
its bound input and bookkeeping, is limited to 1 MiB (1,048,576 bytes). See
[run input limits](../getting-started/first-run.md#1-write-the-task). These storage bounds are
independent of a provider's context window and the selected run size.

## Document fields

`RuntimePlan` is a closed JSON object. Unknown fields are rejected.

| Field      | Required | Value                                                                              |
| ---------- | -------- | ---------------------------------------------------------------------------------- |
| `harness`  | Yes      | Registered harness of the default lane                                             |
| `provider` | Yes      | Provider of the default lane, supported by the selected harness                    |
| `size`     | No       | Overrides the environment size. Otherwise the target default applies if needed.    |
| `nodes`    | Yes      | Object mapping each executable graph node name to a [node binding](#node-bindings) |

Local runs offer `host`, which uses the current machine's CPU, memory and storage; local
validation checks the same catalog as execution. Other targets advertise their own identifiers,
such as `small`, `medium`, or `large`; these are examples, not universal values. Saved profiles
preserve the authored size, and the selected target checks availability at admission.

Optional `workspaceCheckpoints` is a boolean that defaults to `true`. Local CLI runs may set it
to `false` to skip workspace snapshot storage and the Restic dependency. Run history, structured
outputs, usage, and logs remain durable. Restart uses the retained workspace and original graph
input. Selected workspace-checkpoint resume is unavailable when snapshots were disabled.
This controls file snapshots, not external side effects or node retry semantics.
Named targets accept opt-out only when they explicitly advertise
`extensions.workspace_checkpoint_opt_out.kind = "openengine.workspace-checkpoint-opt-out/v1"`.
Clients refuse missing or different capability versions before acquiring access tokens or sending
run/profile bodies. Direct targets and hosted integrations keep checkpoints required by default.
Opted-out hosted graphs cannot contain request or wait nodes, including nested/imported definitions,
and cannot suspend or recover from a checkpoint. History and final outputs remain durable.
See the [host integration API](target-runtime.md#hosted-workspace-checkpoint-opt-out).
The field is accepted in exact and uniform runtime plans and is preserved in saved profiles.

```json
{ "workspaceCheckpoints": false }
```

Optional `activeMemory` controls repository and graph recall/collection independently, and
`globalAgents.postmortem` configures the built-in after-run specialists. Both default to enabled
on local CLI runs and direct targets. The same sections are accepted by uniform runtime files.
Use `globalAgents.postmortem.runtime` for a standalone agent binding or `sourceNode` to reuse
a graph agent. Specifying both is invalid. Postmortem specialists cannot declare MCP servers
or inherit a graph agent's MCP selection. See [Active Memory](../guides/active-memory.md) for
model selection, budgets and opt-out examples.

`harness` and `provider` form the default lane. Every agent node runs on it unless its binding
carries its own [`lane`](#per-node-lanes). `size` applies to the whole run. Model, effort, context
window, output limit, session scope, and connections are chosen per node.

`size` is a run-level resource class. zeroshot records it with the run and reports it in run
status. Use `zeroshot target sizes NAME` to list a named target's sizes. See
[discovery and sizes](target-runtime.md#discovery-and-sizes).

`nodes` keys are graph node names: 1 to 128 bytes matching `[A-Za-z_][A-Za-z0-9_.-]*`.

This plan binds the three agent nodes of the built-in `software-change` template:

```json
{
  "harness": "claude",
  "provider": "anthropic",
  "nodes": {
    "worker": { "kind": "agent", "model": "PROVIDER_MODEL_ID", "sessionScope": "node_instance" },
    "acceptance": { "kind": "agent", "model": "PROVIDER_MODEL_ID", "effort": "high" },
    "code": { "kind": "agent", "model": "PROVIDER_MODEL_ID", "effort": "high" }
  }
}
```

## Harness and provider

Harness and provider identifiers are bounded non-control strings. The host registry validates their
compatibility during admission; see [Harness adapters](../project/harness-adapters.md) for available
pairs and where each adapter runs. The same compatibility rules apply to an agent node's
[`lane`](#per-node-lanes).

`pi/anthropic`, `pi/openai`, `pi/github` and `pi/google` reuse a local Pi login from
`~/.pi/agent`; the other `pi` lanes need a connection.

Pi, Copilot, OpenCode and Hermes gateway lanes carry `GATEWAY_BASE_URL`, `GATEWAY_API_KEY`, and `GATEWAY_API`. The last names the
wire protocol as `openai-responses`, `openai-completions`, or `anthropic-messages`, so one lane
selects the native transport and the model identifier stays opaque and caller-owned. zeroshot
never infers the protocol from the identifier, and an unrecognized value fails before launch.
Pi's gateway model entry carries a node's `contextWindow` and `maxTokens` only when the caller
has declared them; omitted limits keep Pi's own defaults. Built-in-provider endpoint overrides
keep Pi's catalog and receive no synthesized model entry.

To send Pi's `anthropic` lane to a caller-owned Messages-compatible endpoint, declare
`ANTHROPIC_BASE_URL` with any one of the lane's credentials (`ANTHROPIC_API_KEY`,
`ANTHROPIC_AUTH_TOKEN`, or `ANTHROPIC_OAUTH_TOKEN`); a local run also honors the invoking shell's
`ANTHROPIC_BASE_URL`. The endpoint override interpolates the API key only when the connection
supplies it, so a token keeps Pi's own environment authentication. Pi's `openai` lane likewise
honors `OPENAI_BASE_URL` or `OPENAI_API_BASE`. Pi ignores these variables itself, so zeroshot turns each into a provider
override that keeps that provider's own protocol; the `openai` lane therefore needs a
Responses-compatible endpoint, and any other protocol uses `pi/gateway`. A declared endpoint ends
native-login reuse, so the stored login is never sent to that host.

Pi has no permission control of its own, so a contained `pi` run relies on the disposable capsule
rather than a bypass argument.

## Node bindings

`kind` selects an agent, script, decision, request, Git delivery, or comment delivery binding.
Fields belonging to another kind are rejected.

### `script`

A script binding executes a caller-owned program on an existing `step` or `verifier`, using the
node's typed input and output. The node must omit `instructions`. Scripts run locally and on
targets that advertise `openengine.script-bindings/v1`. For a named target, `--validate-only`
checks this capability without running the program. The executable and any dependencies must
be available in the target environment. Durable script effects require local execution.

```json
{ "kind": "script", "command": ["python3", "retrieve.py"], "connections": {} }
```

`command` is an executable followed by literal arguments. zeroshot does not invoke a shell.
There must be 1 to 128 entries, each at most 8,192 bytes, with no NUL characters and at most
65,536 bytes in total. The executable must be nonblank. Paths resolve from the run workspace.
Local scripts inherit a small process environment for executable lookup, the user's home
directory, temporary files and locale. Hosted scripts run as the capsule's unprivileged workspace
writer with a clean environment and a separate home for each execution. Steps and verifiers
share the run's writable workspace. Both placements receive public run variables and explicitly
declared connection fields. Other ambient credentials are not inherited.

The program receives one JSON value on stdin, followed by EOF, and must exit zero with exactly
one JSON value on stdout. For a step, that value is the plain output, validated against the
step's output schema. For a verifier, stdout must be exactly an object with `output`, `signals`
and `diagnostic`, for example:

```json
{ "output": null, "signals": { "status": "logged_out" }, "diagnostic": {} }
```

Every declared signal must be present, with one of its declared labels; extra signals are rejected.
The output and diagnostic must satisfy the verifier's respective schemas. Missing fields, extra
envelope fields, undeclared labels and invalid types produce `malformed`. Signals feed existing
choice guards and remain observable in durable run history, just as agent verifier signals do.

Process input and output are each bounded at 8 MiB. A result must also fit the ledger's
1 MiB serialized completion event, including execution metadata. Stderr streams live to logs and
attach as newline-delimited records, with a trailing partial line flushed at normal EOF. Each line
has a 16 KiB byte limit; oversized lines are discarded completely with one `diagnostics omitted`
notice. Resolved connection values, including multiline pieces and escaped forms, are redacted
before log bounding, including each multiline piece's escaped forms and Unicode escapes in
prefixed diagnostics, malformed JSON and deeply nested records. Matching preserves other text
and does not depend on parsing a complete JSON document.
A redacted top-level JSON object with `"event":"progress"` or `"event":"action"`
is an info record; all other stderr is logged at error level. Each execution emits at most 1,000
stderr records (including omission notices), then one overflow notice, while continuing to drain
the pipe. Cancellation stops live emission and preserves process cleanup and terminal diagnostics.
Stderr continues draining during process cleanup after a failed input or output transfer.
A nonzero exit becomes `crash`, and invalid or oversized
JSON becomes `malformed`. The ordinary graph error and retry rules apply. Cancellation and the
node's optional `timeoutMs` terminate the process tree through the shared process runner.
Linux cleanup also covers detached descendants and controller death; Windows uses Job Objects.
macOS process-group cleanup cannot cover descendants that detach themselves. See
[process ownership](../concepts/execution.md#durable-run-state).
Script nodes record zero native model tokens. Services started separately by the application
may keep indexes or models warm across script invocations. Service lifecycle is application owned.

For a complete routing example, save this as `graph.json`:

```json
{
  "profile": "openengine.graph.full/v1",
  "initialInput": { "kind": "record", "fields": {} },
  "policy": { "policy": "policy.native-v2@1", "default": "deny" },
  "root": {
    "kind": "seq",
    "name": "root",
    "state": { "kind": "record", "fields": {} },
    "promotedStatePaths": [],
    "children": [
      {
        "kind": "verifier",
        "name": "probe",
        "worker": "demo.probe@1",
        "input": { "kind": "null" },
        "output": { "kind": "null" },
        "inputBindings": [],
        "writeBindings": [],
        "attempts": 1,
        "signals": { "status": ["ready", "logged_out"] },
        "diagnostic": { "kind": "record", "fields": {} }
      },
      {
        "kind": "choice",
        "name": "route",
        "state": { "kind": "record", "fields": {} },
        "promotedStatePaths": [],
        "branches": [
          {
            "when": {
              "kind": "in",
              "value": { "source": "signal", "name": "probe", "field": "status" },
              "labels": ["logged_out"]
            },
            "node": { "kind": "fail", "name": "login_required", "reason": "rejected" }
          }
        ],
        "otherwise": {
          "kind": "succeed",
          "name": "ready",
          "output": { "kind": "null" },
          "bindings": []
        }
      }
    ]
  }
}
```

Save the exact runtime plan as `runtime.json`. The default lane is metadata here; no agent is bound
or invoked. Change the last command argument to `logged_out` to take the other route.

```json
{
  "harness": "codex",
  "provider": "openai",
  "size": "host",
  "nodes": { "probe": { "kind": "script", "command": ["python3", "probe.py", "ready"] } }
}
```

Save this deterministic observation as `probe.py`:

```python
import json
import sys

json.load(sys.stdin)
print(json.dumps({"output": None, "signals": {"status": sys.argv[1]}, "diagnostic": {}}))
```

Save `{}` as `input.json`, then run
`zeroshot run --title probe --graph graph.json --runtime-config runtime.json --input input.json`.
Both observations successfully complete the verifier. The graph succeeds on `ready` and follows
the authored `rejected` terminal on `logged_out`; neither observation is a process crash.

#### Durable script effects

For a local step that changes an external system, bind the provider operation to a durable
business key. The step input must contain the named, required string field.

```json
{
  "kind": "script",
  "command": ["python3", "publish.py"],
  "effect": { "namespace": "billing.create-invoice", "keyField": "invoiceId" }
}
```

Choose a namespace and key that distinguish the external account, operation and intended action.
Include the exact authorized payload or its digest in the typed input. Keep credentials out of
both input and output. Every local run using the same controller state directory shares the
journal at `script-effects/journal.sqlite3`. Keep this directory with the installation across
restarts and restore it together with provider records when moving hosts.

The first invocation commits its reservation before starting the program. An identical invocation
with a confirmed receipt reuses the JSON output and checks it against the current step schema.
A different input with the same key or a reservation without a receipt returns a refusal. If
the host or provider disconnects, a failed attempt stays reserved even if the provider may have
accepted the operation. Only return success from the script after obtaining the provider receipt.

Inspect the record and reconcile it after checking the external provider:

```sh
zeroshot effect status billing.create-invoice invoice-42
zeroshot effect confirm billing.create-invoice invoice-42 --fingerprint HASH --receipt receipt.json --evidence "invoice found in provider history"
```

Confirmation records the verified step output for future replay. Neither command calls the
provider or grants a new attempt. The journal is local to this host. Separate hosts executing
the same operation need a shared external reservation authority.

When moving from another controller, export its already-used and unresolved keys in a JSON manifest:

```json
{
  "version": 1,
  "namespace": "billing.create-invoice",
  "holds": [{ "key": "invoice-42", "evidence": "previous provider journal entry 731" }]
}
```

Drain the source controller before taking the final snapshot. Run
`zeroshot effect import-holds billing.create-invoice holds.json` against the destination controller.
Repeated imports preserve existing holds and their first recorded evidence. A collision with a
destination execution aborts the entire import. An imported key appears as `held` and blocks
execution across runs. Import only keys the source still refuses to execute.

### `agent`

| Field           | Required | Value                                                              |
| --------------- | -------- | ------------------------------------------------------------------ |
| `kind`          | Yes      | `agent`                                                            |
| `lane`          | No       | [Harness and provider](#per-node-lanes); default lane when omitted |
| `model`         | Yes      | Provider-owned model identifier, 1 to 2,048 non-control characters |
| `effort`        | No       | `low`, `medium`, `high`, `xhigh`, or `max`; unset when omitted     |
| `contextWindow` | No       | Model context window, 1 to 10,000,000; unset when omitted          |
| `maxTokens`     | No       | Model output limit, 1 to 10,000,000; unset when omitted            |
| `sessionScope`  | No       | `execution` (default) or `node_instance`                           |
| `connections`   | No       | [Connection declarations](#connections); empty when omitted        |
| `mcp`           | No       | [MCP servers and tools](#mcp-servers-and-tools) for this agent     |

Supply the provider's model ID. Each adapter formats native arguments, such as OpenCode's
`<provider>/<model>` locator. zeroshot keeps no model catalog and does not check whether a model
supports the chosen effort. `contextWindow` and `maxTokens` are caller
declarations, never inferences: they are validated at admission, emitted only into the
`pi/gateway` model entry, and otherwise left unset for the provider to default. An absent value
retains the provider's own limit; a present value must be a positive integer in the stated range.

`sessionScope` controls provider conversation state. It does not change graph state or bindings.
Checkpoint continuations and answers to suspended runs restore supported `node_instance` conversations
from the checkpoint, including their provider files. Restarts and `execution` scopes start fresh.
Missing, oversized or unrestorable conversations start new with a system log explanation. Each
controller starts its usage counter at zero; the run retains cumulative usage. Active Memory
delivery sets begin fresh even for a continued conversation.

| `sessionScope`  | Behavior                                                                                                |
| --------------- | ------------------------------------------------------------------------------------------------------- |
| `execution`     | Opens a fresh provider session for each execution of the node, then closes it                           |
| `node_instance` | Reuses one conversation across node-instance visits and supported checkpoint or suspended continuations |

Use `execution` on reviewers when you want an independent check with no leftover context from
earlier passes, and `node_instance` on workers or long-context reviewers when retaining the
provider conversation matters more for cached-input token savings. Graph loop limits apply per
run, so restarting an exhausted run begins a fresh review budget.

If a reused session is lost, zeroshot fails that execution with `session_lost`. It does not open a
replacement session silently.

### `decision`

A decision binding evaluates one categorical question on an existing `verifier`, using the
TypeSafe System One request and response format. It makes a direct HTTP request, with no coding
harness or tool access. Upstream nodes must supply the evidence through ordinary input bindings.

```json
{
  "kind": "decision",
  "api": "systemone",
  "model": "jev-1.14.0",
  "minProbability": 0.85,
  "uncertainLabel": "uncertain",
  "connections": {
    "decisions": ["DECISION_ENDPOINT", "DECISION_API_KEY"]
  }
}
```

All these fields are required. `model` is an opaque, caller-owned identifier; `minProbability`
is a finite number from 0 to 1, inclusive. The example threshold is illustrative: evaluate it
against your chosen model and workload. A decision has no `lane`, `effort`, or `sessionScope`.

The verifier must have instructions, `attempts: 1`, and exactly one signal. Its signal declares
at least two options plus the uncertainty label. For example, `route` can declare
`["simple", "complex", "uncertain"]`. Describe each option in the instructions. The adapter
sends one Choice question named `route`, with the remaining signal labels as criteria and null
descriptions. The complete bound input becomes `state` and must be a string, record, or array.

The output must be a record with exactly these required fields:

| Field           | Payload type                                                |
| --------------- | ----------------------------------------------------------- |
| `choice`        | Enum of the options, excluding the uncertainty label        |
| `probabilities` | Record with one required `number` field for each option     |
| `model`         | `string`, preserving the identifier returned by the service |

The diagnostic must be a record with one required string field named `message`. The adapter
checks the complete distribution, its sum, and its agreement with the chosen option. It emits
the chosen label when its probability is at least `minProbability`; a tie or lower probability
emits `uncertainLabel`. Output preserves the original choice and distribution in both cases.
This threshold uses the winning probability, rather than the provider's separate confidence
statistic. Use normal graph guards on the signal to select an already authored branch.
A decision binding cannot supply the postmortem's agent model. Graphs without an agent
skip Active Memory setup unless you supply an independent postmortem runtime.

Declare exactly `DECISION_ENDPOINT` and `DECISION_API_KEY` through named connections. Local runs
resolve these fields from saved connections or the invoking environment. Named targets use their
connection resolver. Supply the full POST endpoint, including its path:

| Service                        | Example `DECISION_ENDPOINT`                          |
| ------------------------------ | ---------------------------------------------------- |
| TypeSafe                       | `https://api.typesafe.ai/v1/systemone`               |
| OpenRouter                     | `https://openrouter.ai/api/v1/systemone`             |
| Vercel TypeSafe-compatible API | `https://ai-gateway.vercel.sh/typesafe/v1/systemone` |

Use that service's bearer API key and model identifier. The adapter preserves the supplied path
and accepts additional response metadata. Endpoints must be absolute HTTP(S) URLs without
embedded credentials, a query, or a fragment. It follows no redirects. Requests and responses
have a 4 MiB bound and each evaluation has a sixty-second ceiling, within any shorter authored
node timeout. Cancellation interrupts HTTP work; a failed request does not silently retry or
become an uncertainty signal. Known usage survives invalid answers; unavailable usage remains
incomplete. Settled outcomes use ordinary run persistence and checkpoint replay.

The profile editor's **Decision model** worker creates a verifier with this contract. Choose
the model and probability threshold, then bind its evidence inputs and configure the named
connection. Changing option labels also requires updating the output enum and probability
fields to match. Targets must advertise `openengine.decision-models/v1` before the CLI submits
or stores a decision-bearing profile. Other question types and provider-specific extensions
are outside this binding's current contract.

### `git_delivery`

| Field                 | Required | Value                                                       |
| --------------------- | -------- | ----------------------------------------------------------- |
| `kind`                | Yes      | `git_delivery`                                              |
| `connections`         | No       | [Connection declarations](#connections); empty when omitted |
| `pullRequestFeedback` | No       | `consider` (default) or `ignore`                            |

A `git_delivery` binding has no model, effort, session scope, or lane. Admission accepts it only on
a `verifier` node whose worker is one of the built-in delivery workers:

| Worker                         | Accepts `pullRequestFeedback: ignore` |
| ------------------------------ | ------------------------------------- |
| `builtin.git-delivery.push@1`  | No                                    |
| `builtin.git-delivery.pr@1`    | No                                    |
| `builtin.git-delivery.pr@2`    | Yes                                   |
| `builtin.git-delivery.merge@1` | No                                    |
| `builtin.git-delivery.merge@2` | No                                    |
| `builtin.git-delivery.merge@3` | Yes                                   |

The delivery verifier cannot have authored `instructions`, must use `attempts: 1`, and must declare
the output, signals, and diagnostic of its worker's fixed contract. `zeroshot template show
software-change --pr` prints a delivery node with the current contract.

A graph can contain at most one delivery node, and no other executable node may run in parallel with
it, either as a `par` sibling or inside a `map` that can have more than one item. A hosting service
may require exactly one delivery node; zeroshot Platform quick runs require one. See
[concurrent workspace changes](../concepts/execution.md#concurrent-workspace-changes).

`ignore` skips pull-request discussion. CI, conflict, freshness, and merge-policy checks still apply.

### `issue_delivery`

Binds `builtin.issue-delivery.write@1`, a trusted verifier without instructions, model, lane or
provider session. Settings are `maxIssues` (default 10, range 1–1,000), `destinations` (repository, Boards/Jira project, or Linear team URLs), and `connections`. Source-bound forge nodes default to the source repository or Azure project. A named resource connection requires explicit destinations. Its input is `issues`, its output is
`issues: [{url}]`, its signals are empty and its diagnostic type is null. It may execute in loops,
maps and after delivery, and does not satisfy a required-delivery policy. See
[Issue nodes](../guides/forge-delivery.md#issue-nodes) for the complete contract.

### `comment_delivery`

This binding accepts only `kind: "comment_delivery"` and optional `connections`. It has no model,
lane, effort, or provider session. It binds a verifier using `builtin.comment-delivery.post@1`
with that worker's fixed input/output, signal, and diagnostic contracts and no authored instructions.

The node reads a required discussion `url` and report `body`, plus optional captured `reviewScope`.
Its URL and present scope bind directly from required caller input; they cannot change before
publication. A graph permits one trusted delivery node, and comment publication must follow all
other executable work and cleanup, outside loops and maps. The confirmed native result appears in `status.metadata.deliveryReceipt`, independently of
graph-authored terminal output. Declare the installation fields and token of a named resource connection to publish independently of the checkout. The receipt then includes `destinationBinding` with the requested URL, provider and canonical base. See [Review an issue or pull request](../guides/review.md).

## Per-node lanes

A lane is one harness and provider pair. The plan's `harness` and `provider` are the default lane
for every agent node, and an `agent` binding can carry its own `lane`. A node's effective lane is
its `lane`, or the default lane when it has none. `size` stays run-level.

This plan binds the same three nodes as the [first example](#document-fields). `worker` runs
on the default `codex`/`openai` lane, and both reviewers run on Claude Code:

```json
{
  "harness": "codex",
  "provider": "openai",
  "nodes": {
    "worker": { "kind": "agent", "model": "PROVIDER_MODEL_ID", "sessionScope": "node_instance" },
    "acceptance": {
      "kind": "agent",
      "lane": { "harness": "claude", "provider": "anthropic" },
      "model": "PROVIDER_MODEL_ID",
      "effort": "high"
    },
    "code": {
      "kind": "agent",
      "lane": { "harness": "claude", "provider": "anthropic" },
      "model": "PROVIDER_MODEL_ID",
      "effort": "high"
    }
  }
}
```

Each `model` goes to the provider of its node's effective lane, so here `worker` needs an OpenAI
model identifier and the reviewers need Anthropic ones.

- `lane` follows the same [harness/provider admission rules](#harness-and-provider) as the run
  level. An invalid pair is rejected when the plan is admitted.
- A `git_delivery`, `issue_delivery` or `comment_delivery` binding cannot carry a `lane`.
- A `lane` equal to the run-level pair is accepted, and the node runs exactly as it would without
  one. It is still a `lane` field, so the [target support](#target-support) check applies to it and
  older binaries reject it. Omit `lane` when a node should use the default lane.

zeroshot starts one harness adapter for each distinct effective lane, and each node runs on its own
lane's CLI. Model, effort, session scope, and connections stay per node. Provider access defaults
also come from each node's effective lane; see [Connections](#connections).

### Target support

Targets that support lanes advertise `openengine.node-runtime-lanes/v1` in their discovery
document. Before the CLI submits a run or stores a profile on a target, it checks the plan. If any
node carries a `lane` and the target does not advertise the capability, the command fails after
reading the target's discovery document and before it requests an access token or sends the plan:

```text
target operation failed: target does not support per-node runtime lanes (openengine.node-runtime-lanes/v1)
```

Plans without a `lane` do not require the per-node capability. Targets separately advertise enabled
harness/provider pairs through `openengine.runtime-harnesses/v1`; see [Targets](../concepts/targets.md).
Older zeroshot binaries reject a plan that contains a `lane` field when they read it.

Local profiles are saved together in one file in the configuration store (`ZEROSHOT_CONFIG_DIR`).
Once any local profile carries a `lane`, an older binary cannot read that file at all. Every local
profile command, `--profile local:NAME` run, and `zeroshot acp` session then fails, including for
profiles without lanes:

```text
local controller operation failed: local profile store is malformed
```

To run an older binary beside a newer one, give it its own `ZEROSHOT_CONFIG_DIR`. To recover, remove
the profile or its `lane` fields with the newer binary.

### Local runs

Before any agent starts, a local `zeroshot run` or `zeroshot resume` checks that each lane's
registered executable is available. By default, Zeroshot looks on `PATH`. A missing executable
fails the command and prevents `resume` from continuing the run. Here is a typical error.

```text
lane claude/anthropic needs the `claude` executable on PATH
```

If another program named `pi` comes first on `PATH`, set `ZEROSHOT_PI_BIN` in the shell that
starts local `run`, `resume` or `acp`, for example `export ZEROSHOT_PI_BIN="/opt/pi/bin/pi"`.
Use an absolute path to a trusted executable without arguments. Zeroshot uses that file for
both the Pi version check and the agent. An empty, relative or unusable path fails the Pi
lane without searching `PATH`. Unset the variable to restore normal lookup. This setting
does not apply to registered targets or hosted runs.

A `resume` that restores a workspace checkpoint checks after the restore, so an executable that only
the checkpoint contains is still found. Its message follows
`controller exited before becoming ready:`.

`zeroshot acp` runs the same check when each session opens, against that session's workspace, and
the session request fails with the same message. When every `PATH` entry is absolute, it also
checks at startup. An empty or relative entry resolves against the directory the harness starts in,
which is known only per session, so then the startup check is skipped. The check does not inspect
login state; a missing login surfaces at that lane's first turn. Lanes with native-login support reuse
their harness's login. Other lanes need provider connection fields; see
[Runtimes and connections](../concepts/runtimes-and-connections.md#runtime-configuration-contains-names-not-secret-values).

## Coverage

`nodes` contains exactly one binding for every `step` and `verifier` in the graph, keyed by the node
name. Structural nodes (`seq`, `choice`, `par`, `loop`, `map`) and terminal nodes (`succeed`,
`fail`) never get a binding. Admission rejects:

- a missing binding for an executable node;
- a binding for a structural, terminal, or unknown node;
- a `git_delivery` binding on a `step`, or on a verifier that does not use a delivery worker;
- an `agent` binding on a node that uses a delivery worker;
- an `agent` binding on a node without authored `instructions`;
- a worker reference reused on several nodes with a different contract or binding kind. Request
  nodes are the exception: each may declare its own signals and output.

## Connections

`connections` maps a connection key to the exact environment field names the node may receive.
Values come from the submission environment or a target connection store at run time.

Pi, Copilot, OpenCode and Hermes `gateway` lanes use the fields below. `GATEWAY_API` selects the
[wire protocol](#harness-and-provider).

```json
{
  "connections": {
    "gateway": ["GATEWAY_BASE_URL", "GATEWAY_API_KEY", "GATEWAY_API"]
  }
}
```

| Item                       | Limit                                                                  |
| -------------------------- | ---------------------------------------------------------------------- |
| Connection key             | 1 to 128 bytes, no control characters                                  |
| Field name                 | `[A-Za-z_][A-Za-z0-9_]*`, at most 128 bytes                            |
| Field list                 | At least one name, no duplicates                                       |
| Keys per node              | At most 64                                                             |
| Field names per node       | At most 64, and one name cannot appear under two keys in the same node |
| Unique field names per run | At most 64 across all nodes                                            |

The per-run limit also counts the connection fields and variable names of an attached runtime
environment. Each connection value must be 1 byte to 64 KiB with no NUL. The static connection
values supplied for one run, counting each key and field name with its value, must fit in 256 KiB.

When a node omits `connections`, zeroshot derives provider access from that node's
[effective lane](#per-node-lanes) for the execution placement. Local native logins need no
declaration; contained targets and non-native providers receive the canonical requirements listed in
[Runtimes and connections](../concepts/runtimes-and-connections.md#runtime-configuration-contains-names-not-secret-values).
A run's connection requirements are the union over its nodes, so a plan that mixes lanes can require
the fields of several providers.

## MCP servers and tools

Use `mcp` on an agent to select named servers and the tools the agent sees. For example, the
worker can update an issue while the reviewer can only see the lookup tool in its MCP catalog.

```json
{
  "harness": "codex",
  "provider": "openai",
  "nodes": {
    "worker": {
      "kind": "agent",
      "model": "MODEL_ID",
      "mcp": { "issues": ["get_issue", "update_issue"], "docs": "*" }
    },
    "reviewer": {
      "kind": "agent",
      "model": "MODEL_ID",
      "lane": { "harness": "claude", "provider": "anthropic" },
      "mcp": { "issues": ["get_issue"] }
    }
  }
}
```

Use the original, case-sensitive tool names reported by the server. Each key follows the
[connection key rules](#connections). An agent can select up to 64 servers. For each server, use
a nonempty list of up to 1,024 distinct names containing 1 to 128 ASCII letters, digits,
underscores, periods or hyphens. The string `"*"` selects **all current and future tools**.
Patterns in lists, duplicate names and empty lists are invalid. Omit the field or use `{}`
to request no managed servers. Scripts and delivery workers cannot declare MCP servers.

Save only keys and tool names. Provider scopes govern permitted operations. Native filtering
controls what the model sees. A shell or shared workspace can provide other ways to reach a service.

On a [target that advertises MCP support](target-runtime.md#managed-mcp), the host resolves the
keys for the launch and checks the authenticated tool catalog. A missing grant, missing tool or
unsupported selection blocks the launch. Check the connection and reconnect if necessary.

### Local MCP logins

If a server already works in the same harness under your account, you can usually reuse that
login. Use its exact user-level server name as the key in `mcp`. For example, a worker running
Codex and a reviewer running Claude Code both need an `issues` entry in their own configurations.
Each harness manages its own credentials and refresh. If a grant expires and cannot refresh,
sign in to that server in the harness before retrying.

| Harness     | User configuration                                                                           | Local selection requirements                                             |
| ----------- | -------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------ |
| Codex       | `~/.codex/config.toml` or `$CODEX_HOME/config.toml`                                          | Use an enabled entry in `mcp_servers`.                                   |
| Claude Code | `~/.claude.json` or `$CLAUDE_CONFIG_DIR/.claude.json`                                        | Use a user-level entry enabled for the working directory.                |
| Copilot     | `~/.copilot/mcp-config.json` or `$COPILOT_HOME/mcp-config.json`                              | Use a CLI with RPC v4 and an enabled server.                             |
| Pi          | `~/.pi/agent/mcp.json` or `$PI_CODING_AGENT_DIR/mcp.json`                                    | Use Pi 1.10.0 or later. Avoid project overrides for selected names.      |
| Antigravity | `~/.gemini/config/mcp_config.json` or the legacy `~/.gemini/antigravity-cli/mcp_config.json` | Use Antigravity 1.6.1 or later and allow symbolic links to native state. |

An explicit selection uses user-level definitions. Zeroshot rejects missing entries, conflicting
native overrides and selections that would broaden a configured tool allowlist. The local CLI
discovers available tools when it connects. Some CLIs can continue without a tool if the server
is down or the grant fails.

Local stdio servers still manage their own service logins. If a server needs environment
variables, make them available to the node through [connections](#connections). A Pi node with
a separate model credential or endpoint uses a private profile. It can link an existing
`mcp-auth.json` where symbolic links are available, but cannot use a server that needs the
user's model account through `auth`.

Omit `mcp` to keep the harness's usual local behavior, including its own server discovery.
An omitted or empty selection does not switch off native servers.

## Uniform runtime configuration

`--uniform-runtime-config` accepts a single agent configuration and expands it into a full plan:

| Field            | Required | Value                                                                                                   |
| ---------------- | -------- | ------------------------------------------------------------------------------------------------------- |
| `harness`        | Yes      | As in `RuntimePlan`                                                                                     |
| `provider`       | Yes      | As in `RuntimePlan`                                                                                     |
| `size`           | No       | As in `RuntimePlan`, overrides the environment size                                                     |
| `model`          | Yes      | As in an `agent` binding                                                                                |
| `effort`         | No       | As in an `agent` binding                                                                                |
| `contextWindow`  | No       | As in an `agent` binding                                                                                |
| `maxTokens`      | No       | As in an `agent` binding                                                                                |
| `maxConcurrency` | No       | Run-wide execution limit, default 64, range 1–65,536; also supported in exact plans and saved profiles. |
| `sessionScope`   | No       | As in an `agent` binding                                                                                |
| `connections`    | No       | Applied to every agent node                                                                             |
| `mcp`            | No       | [Servers and tools](#mcp-servers-and-tools) for each authored agent, including reviewers                |

`contextWindow` and `maxTokens` are available in both an exact `agent` binding and a uniform
runtime configuration. They are caller declarations and are never inferred from the model
identifier.

The CLI applies these values to agent bindings. It uses `request`, `git_delivery` or
`comment_delivery` or `issue_delivery` bindings for the corresponding built-in worker references.

When selecting the built-in `software-change` template, omitted `sessionScope` defaults to
`node_instance` for `worker` and `execution` for its reviewers. The worker retains its session
through implementation and every repair; reviewers start fresh each pass. An explicit uniform
`sessionScope` still applies to every agent. Exact runtime plans and saved graphs retain their
authored scopes; use `node_instance` on `worker` in an exact plan to retain its session.

For `auto-research`, an omitted uniform `sessionScope` defaults to `node_instance` for `explorer`,
`synthesizer`, `challenger`, and `researcher`, and `execution` for `reviewer`. The normal round has
these five agent bindings; `--push` adds `checkpoint_delivery`. Exact plans must supply these node
names and their desired scopes. Existing saved profiles keep their stored topology and runtime.

A uniform configuration applies one lane to every agent node. Neither `--uniform-runtime-config` nor
the Python SDK's `UniformRuntime` can express [per-node lanes](#per-node-lanes); use an exact
`--runtime-config` or an opaque `RuntimePlan` instead.

## Template delivery bindings

Built-in templates own their delivery nodes. `software-change` defaults to a pull-request delivery
verifier named `deliver`; `--push` and `--ship` select push and merge delivery, and `--delivery none`
omits delivery. The existing `worker` handles delivery repairs. With
`auto-research`, `--push` adds only the trusted `checkpoint_delivery` node; the researcher and
reviewer already handle the round records and delivery description.
`single-worker` has no delivery modes.

The CLI inserts a `git_delivery` binding. PR and merge delivery resolve the default connection for
the selected forge repository when the binding has no explicit connection. Git
transport uses the selected [source credentials](../concepts/targets.md#source-and-delivery-credentials).
`--no-pr-feedback` (requires pull-request or merge delivery) sets `pullRequestFeedback` to `ignore`.
See [delivery feedback](execution.md#delivery-feedback) for forge authorization
rules and lookup failure behavior.

A uniform configuration binds the added agent nodes too. An exact `--runtime-config` must bind
all agent nodes itself. Software-change uses `worker`, `acceptance`, and `code` with every delivery
mode. It may omit the delivery node; if it includes it, the binding must be `git_delivery`. List the executable nodes
with `zeroshot template show TEMPLATE` plus the same delivery flag.

Custom graphs author delivery in both the graph and the plan.

## Contributed harnesses

Official local builds include contributed OpenCode and Hermes adapters; their native CLIs are
installed separately. See [Harness adapters](../project/harness-adapters.md) for available providers,
target support and the shared execution and Active Memory contracts.

## Per-node native harness configuration

An agent binding can include optional, secret-free `harnessConfig` beside `model` and `effort`.
It is one JSON object, bounded to 64 KiB of encoded JSON, containing only `args` (an array of
argument strings) and/or `options` (a JSON object). Each adapter supports the carriers below.
Omitting it preserves existing behavior. Nodes sharing a lane can have different configuration:

```json
{
  "harness": "claude",
  "provider": "anthropic",
  "nodes": {
    "writer": { "kind": "agent", "model": "your-model" },
    "reviewer": {
      "kind": "agent",
      "model": "your-model",
      "harnessConfig": { "args": ["--tools", "Read,Grep,Glob"] }
    }
  }
}
```

| Harness     | Carriers                                                                               | Example `harnessConfig`                                                          |
| ----------- | -------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------- |
| Codex       | `args` for native app-server configuration and permission options                      | `{"args":["--config","web_search=\"disabled\""]}`                                |
| Claude Code | `args` for native print mode; one inline `--settings` JSON object is supported         | `{"args":["--tools","Read,Grep,Glob"]}`                                          |
| Copilot     | `options` for native `session.create` / `session.resume` parameters                    | `{"options":{"availableTools":["view","grep"]}}`                                 |
| Pi          | `args` for native JSON mode                                                            | `{"args":["--tools","read,grep"]}`                                               |
| Antigravity | `args` for native headless mode; one inline `--settings` JSON object is supported      | `{"args":["--mode","plan"]}`                                                     |
| OpenCode    | `args` for native `run`; `options` for native inline configuration                     | `{"options":{"permissions":[{"action":"edit","resource":"*","effect":"deny"}]}}` |
| Hermes      | `options` over its native loaded configuration before native policy/agent construction | `{"options":{"agent":{"max_turns":12}}}`                                         |

On a Docker or Helm target, a Codex/OpenAI node can use
`{"options":{"auth":"chatgpt"}}` as its entire `harnessConfig`. See
[signing in with ChatGPT](../concepts/targets.md#direct-chatgpt).

Argument strings are passed directly, without a shell. Native options retain native semantics:
unknown JSON keys may be accepted or ignored, and native versions may behave differently.
zeroshot validates the envelope and reserved controls, not a catalog of native settings or tools.
This feature does not guarantee a read-only filesystem or protect `tests/` when an allowed native
tool can write files.

`args` configures native options; positional task messages and unbound `@file` inputs are reserved
for zeroshot. Each CLI adapter recognizes its native separated option operands (including Claude's
variadic tool lists and Pi's `--tools -read`). For other option syntax, bind a value explicitly with
the harness's joined form, such as `--native-option=value`; unknown option names still reach the
harness. Native values are not validated or translated. A bare value after a no-value switch is
rejected with its `harnessConfig.args` index instead of being appended or queued as another prompt.

Overrides apply only to that node's invocation/session and remain present on correction turns,
provider continuation, and node-instance revisits. Native configuration discovery remains enabled
as before; supplied values override only supported settings. OpenCode/Hermes objects merge recursively
with existing native objects; supplied arrays/scalars replace their native values. User and repository
configuration files are never edited. Changing a lane preserves the authored object for review;
the new harness interprets it without translation. JSON import/export and saved profiles retain it.
Python `RuntimePlan` mappings accept it unchanged; `UniformRuntime(harness_config=...)` supplies the
same object to every generated agent binding.

zeroshot reserves model/provider selection and credentials, private state, workspace/session identity,
transport, prompt and response contracts, required hooks, and cleanup/cancellation. Conflicts identify
the node, harness and configuration path or flag. Credentials must use declared connections. Opaque
Claude `--settings` files and runtime-changing Codex profiles are excluded because they can replace
owned controls; ordinary native user/project discovery still works. Contained placements also retain
host-owned permission/resource requirements. Locally, nonempty Claude, Codex and Antigravity
overrides suppress automatic permission bypass; permission inspection never becomes arbitrary CLI
validation. Antigravity reads `-name` and `--name` alike, so both spellings of a reserved option
are refused. Its `--agent` and `--add-dir` are reserved too: an added directory contributes its own
hooks and can become the working directory of the agent's commands. Its `--settings` must be one
inline JSON object that leaves `modelProvider` to zeroshot.

Hook-trust bypass and session redirection are reserved, including Codex
`--dangerously-bypass-hook-trust` and `--worktree`, Claude `--safe-mode`, `--background`/`--bg`
and `--cloud`, and Pi `--fork`. Contained Pi also owns tool selection and project trust under
their native aliases, including `-t`/`--tools` and `-a`/`--approve`. Local Pi tool modifiers such
as `{"args":["--tools","-read"]}` are passed through: Pi's exact short tokens do not treat
`-read` as the reserved `-r` option.
For OpenCode, Zeroshot reserves `--standalone`, `--server` and `--worktree`/`-w` to control
session launch and workspace selection, and `--pure` to load its managed plugins. It also
reserves `providers`, `agents`, `plugins` and `commands` and their singular aliases in node
options. Native user and project configuration can still supply these settings.

Codex command tokens (`exec`, `app-server`, `resume`, `fork`, `review`, `help`) are runtime-owned anywhere
in `args`; if a native option needs one as a literal value, use its `--option=value` form.
Codex sandbox and approval shorthand options are translated to app-server configuration overrides;
`--config` TOML values remain native.
Codex prompt attachments (`--image`/`-i`) are also runtime-owned. Claude reserves `--from-pr`, `--teleport`, `--system-prompt-file`
and `--append-system-prompt-file` to preserve session and prompt ownership.

Generated review-loop reviewers and built-in auxiliary memory agents retain inherited `harnessConfig`,
so copying a binding does not broaden its native restrictions. Reviewers still receive fresh sessions
and do not inherit credentials. Built-in defaults are unchanged when configuration is absent. Active
Memory installs its existing hooks/plugins independently; Claude inline settings compose with its owned
hook in a single layer. Restrictions can prevent an auxiliary agent from completing its work.

A native launch or session-initialization rejection fails the node with the native cause through
normal bounded, redacted diagnostics and authored error routing. It does not trigger response
correction, configuration fallback, or adapter retries of rejected initialization. Settings accepted
or ignored by the native harness have no effective-configuration acknowledgement or added preflight.

## Host-run wait verifier

The worker `builtin.request.wait@1` uses the fieldless binding `{"kind":"request"}`. It is a
verifier with no instructions or `timeoutMs`, exactly one attempt, no output beyond JSON null,
signal `wait: ["elapsed"]` and diagnostic record `{message: string}`. Its fixed input schema is a
record with optional string `dueAt` and integer `durationMs` fields. Supply exactly one, for example
`{"dueAt":"2026-12-01T09:00:00+01:00"}` or `{"durationMs":3600000}`. Bind these inputs from graph
state using ordinary input bindings. `--uniform-runtime-config` supplies the request binding.

Past times and nonpositive durations succeed immediately. Missing/both fields, malformed times
(including times without an offset), and deadlines over 30 days ahead produce `refusal` with a
log explanation. Waits use wall time and recheck within one minute after machine sleep.
Only seq, choice and loop placement is supported; par or map ancestry is refused.

A host may configure an in-place threshold. A remaining duration at least that threshold suspends
the attempt at its checkpoint with reason `wait` and `wait.dueAt`. A suspension request during an
in-place wait does the same. Continuation is refused before due and skips the settled wait once
due. Local and direct targets have no threshold and wait in place by default.

Targets advertise strict marker objects under discovery extensions: `request_wait` is
`{"kind":"openengine.request-wait/v1"}`, `run_suspension` is
`{"kind":"openengine.run-suspension/v1"}`, and `run_vectors` is
`{"kind":"openengine.run-vectors/v1"}`. Unknown extension keys are ignored; extra fields inside
these markers are invalid. Clients require the relevant marker before requesting credentials,
sending a plan or control body, or opening a session.

## Execution concurrency

Optional `maxConcurrency` limits executing leaf nodes and Zeroshot-owned auxiliary agents across
the run. Its effective default is 64 on every placement; explicit values range from 1 through
65,536. Admission records the effective value in run metadata. Queued work has no execution
identity, attempt, or timeout until admission. Map `maxItems` independently limits active complete
item bodies. Neither limit changes the separate 65,536 logical-visit and loop-entry ceilings.

## Human request binding

`{"kind":"request"}` also binds the host-run verifier `builtin.request.ask@1`. Its record input
requires string `text` and may declare additional typed fields using ordinary `inputBindings`.
These additional fields are frozen in the request's `values` map before publication and shown
literally alongside the question. Its record output may include nested records, arrays and filepaths,
authored signals, the fixed `{message: string}` diagnostic, one attempt and no instructions.
It has no model, lane, credentials or provider session. `--uniform-runtime-config` recognizes it.
Request nodes require workspace checkpoints and can appear in parallel branches and map items.
Stack profiles exclude requests. The deadline is `timeoutMs` from request creation, 7 days by default and at
most 30 days. `answer` validates signals and output and continues the same run; late answers settle
with the existing `timeout` error. `inbox` reads pending or historical questions from vectors.
Named targets require `openengine.request-ask/v1`. See [Ask a person](../guides/ask-a-person.md).

`{"kind":"request"}` also binds `builtin.request.inbox@1` on supporting hosted targets. Its input
record has only optional string `fromRunId`. Declare `inbox: [received, timeout]`, the fixed
`{message: string}` diagnostic, and an output record with optional string `runId` and `requestId`.
A received result contains both IDs; a timeout contains `{}`. It permits one attempt, no
instructions or artifacts, requires checkpoints, and uses a seven-day default `timeoutMs` with a
thirty-day maximum. Uniform runtime expansion preserves this builtin. See
[Private child requests](../guides/request-inbox.md) for parallel/map waits, explicit timeout
routing, access and recovery.
