---
description: 'Target discovery, local harness configuration, permissions and workspace export.'
---

# Target runtime contracts

[Targets](../concepts/targets.md) covers choosing and connecting a target.

## Register an outbound runner

For a first job, follow [Register a runner](../guides/registered-runners.md).
For a custom implementation, see the [registered target protocol](registered-target-protocol.md).

Create a registration with your hosting service. On the runner, paste the command
it provides. Use a dedicated account. The service can run code with that account’s
access to files, local logins and the network. For containerized workers see the
[Docker image](https://github.com/the-open-engine/zeroshot/blob/main/docker/zeroshot-target/README.md) or
[Helm chart](https://github.com/the-open-engine/zeroshot/blob/main/charts/zeroshot-target/README.md).

```sh
zeroshot target serve --connect https://example.org --registration "$TARGET_ID" --enrollment-code "$ONE_USE_CODE"
```

An inline code can appear in shell history and process listings. To avoid this, put the
one-use code in an owner-only file and replace `--enrollment-code "$ONE_USE_CODE"` with
`--enrollment-file "$HOME/enroll.code"`. Delete the file after the first connection.

To restart, omit the one-use credential. The same registration UUID selects the same
state directory and must match the target identity returned by the service.

```sh
zeroshot target serve --connect https://example.org --registration "$TARGET_ID"
```

Each registration uses `runners/<UUID>` inside the local state directory. On Unix
the default is `$HOME/.local/state/zeroshot/runners/<UUID>`. A configured
`XDG_STATE_HOME` replaces `$HOME/.local/state`, and `ZEROSHOT_STATE_DIR` overrides
the entire local state directory. To use an existing runner volume, add
`--storage PATH` to every command. This also works without `--registration`.
Keep the directory to preserve accepted submissions, history, checkpoints and local
memory. The runner stores the reusable credential unencrypted in an owner-only
`registered/identity.json` file there. To rotate it, pass `--rotate` with a fresh
one-use code for the same registration. On a new machine, omit `--rotate`.

The runner opens an outbound HTTPS connection. By default it serves one attempt at a time.
The [Kubernetes backend](https://github.com/the-open-engine/zeroshot/blob/main/charts/zeroshot-target/kubernetes.md)
runs each Git attempt in a separate pod, up to the configured slot count. The same Helm
release can instead accept direct submissions on its private Service. Keep the coordinator
volume across upgrades. It owns the run history and the identities of the worker pods and claims.
A failed run with checkpoints enabled retains its workspace for seven days. Success releases
the claim once the worker stops. A storage class with reclaim policy `Retain` can keep the
underlying volume after claim deletion.

A registered runner exposes no incoming public listener, editor or login management. HTTP is allowed
only on loopback for development.

Run each harness's normal login as the service account, or configure named connections
with `zeroshot connection set` on that machine. Reconnect to refresh advertised names and
provider availability. A configured native login can still expire. Sign in again as the same
user if a harness rejects its credentials. Install Restic alongside Zeroshot or on the service
account's PATH for checkpoint capture. Hosts without Restic require `workspaceCheckpoints: false`.

Registration uses the same run submission, status, log, force-stop and checkpoint operations
as direct targets. The authenticated upstream can read individual run histories. Workload
data can pass through the service during submission and observation. A credential proxy scopes
credential delivery to specified destinations. It does not enforce network isolation.

The built-in runner defaults to one execution slot. To run up to four attempts on this host,
restart the same registration with its existing storage and add `--max-concurrent-runs 4`.
The limit applies to every supported workload, including Git repositories and workspaces
without Git. Each attempt holds a slot from preparation through cleanup. A parked run keeps
its workspace and reacquires a slot to continue. Retrying the same accepted submission
returns its receipt even when every slot is occupied.

Size the limit for the host and provider quotas. Each attempt has a separate workspace,
lease and scoped credentials. Native attempts share the service account's logins, filesystem
permissions and network access. Use a separate account or machine for mutually untrusted work.
Direct listeners can opt into the same limit. Omitting the option leaves their previous
admission behavior unchanged. For Kubernetes set `execution.maxConcurrentRuns` in Helm.

A registered runner has 32 [transport streams](registered-target-protocol.md#multiplex-byte-streams).
Running an attempt does not hold a stream for its lifetime. If a reply is lost,
[retry with the same submission key and input](runner-operations.md#lost-replies).

### Limit what a registered runner offers

A runner advertises detected features each time it connects. Restart the runner after changing
credentials or options. Use the same storage directory and omit the one-use enrollment file.

```sh
zeroshot target serve --connect https://example.org --storage /srv/runner \
  --hide-provider codex/openai --hide-connection github \
  --disable-capability memory,checkpoints
```

Use `--disable-capability` for `native-login`, `connections`, `history`, `memory`, `checkpoints`,
`upstream-proxy`, `managed-mcp`, `run-workspaces`, `file-inputs` or `files`. Disabling the upstream
proxy also disables managed MCP.
A client can provide missing credentials or decline incompatible work. Hiding a login or key
affects automatic resolution. It cannot isolate code running under your account from your files.
Disabling history hides history queries. Status and live control still require workload data.

A compatible scheduler can match advertised hardware and operator labels. For example, add
`--label zone=eu-1 --label pool=lab --gpu-count 2` to the outbound command. Set only the
number of GPUs available to the workload. A declaration does not provision devices or change
the slot count. Use distinct public keys. The complete advertisement must fit in one 65,541-byte frame. Each key and value can
contain 1–64 ASCII letters, digits, dots, underscores or hyphens. Never include secrets.
Leave these options unset when connecting to a server that predates resource metadata.

### Files on a registered runner

A native runner can start without a Git repository. Its three independent capabilities are
off in contained mode.

- `run-workspaces` accepts a managed workspace in place of a Git source. An empty
  workspace works even if both file capabilities are disabled.
- `file-inputs` accepts temporary copies from the authenticated upstream. These can supply
  file parameters or the initial contents of a managed workspace.
- `files` lets a submission select named files or directories from this runner’s org library.
  The runner pins the selected contents when it accepts the submission. While a job waits
  upstream, edits to the runner’s library may still change those contents.

To populate the library, use the runner account and its registration ID. For instance,
with an absolute storage path of `/srv/runner` and the registration UUID in `TARGET_ID`, run the following commands.

```sh
export ZEROSHOT_STATE_DIR="/srv/runner/runner-$TARGET_ID"
zeroshot file upload --scope org ./build-tools build-tools
zeroshot file list --scope org
```

Use a dedicated shell for that state directory. Anyone authorized to submit to this runner
can ask it to consume those files. Keep secrets out of the library. A selection addresses a
named tree or member, never a host file path. The org prefix `.zeroshot-staging/` is reserved
for temporary transfers. Reconnection clears abandoned copies while preserving accepted
pins. The reverse connection cannot list, download or administer the operator’s library.

### Publish artifacts on a registered runner

The operator chooses one destination for the runner with
`ZEROSHOT_RUNNER_ARTIFACT_STORAGE` or the Helm value `runner.artifactStorage`.
This covers explicit final outputs and request attachments, including directories.
Publication works independently of initial file inputs and library access.

| Value | Where files remain |
| --- | --- |
| `runner` (default) | In persistent storage for this registration. Downloads require a live connection with the original credentials. |
| `platform` | On the upstream service after it verifies and accepts the complete capture. |
| `disabled` | The runner advertises no support for publication. |

On Kubernetes the coordinator keeps each capture before releasing its worker.
Budget space for active transfers and retained files on the persistent volume.
Changing the destination leaves existing receipts in place. Download runner-held
files you need before rotating credentials or removing the registration.

### Select a saved environment

On a target that advertises saved environments, add
`--target platform --environment-ref org:0192af4c-7b8c-744f-92d3-21cfaa1bc671`
to a `zeroshot run` command. Use `user:UUID` for a personal environment. This works
with either a Git source or a managed workspace, including saved profiles. The target
resolves the environment when it accepts the run. The CLI requires an explicit target,
checks that it offers this capability and never queues the selector locally.
Use only one of `--environment-ref`, `--environment` and `--no-environment`.

## Queue a direct submission on the CLI machine

```sh
zeroshot target add lab --direct --allow-offline --url http://127.0.0.1:8080
zeroshot target queue list
zeroshot target queue cancel RUN_ID
```

Register the direct target while it is online. `--allow-offline` opts in to storing replayable
submissions locally during outages. A busy target can also leave work queued. The CLI returns
`queuedLocally: true` with the run ID. Its detached dispatcher retries against the same registration.
Run `target queue list` after a machine restart to resume dispatch. Cancellation of an unconfirmed
submission waits for the target to report its state before attempting to stop it.
Resolve pending submissions before removing a target. If a submission stays in `stopping`,
check the original machine and make sure the attempt has stopped and cannot start later.
Only then run `zeroshot target queue cancel RUN_ID --confirmed-stopped` to discard the local
entry. This confirmation sends no stop request and cannot undo work already performed.

The queue stores frozen workload inputs, source revision and selected connection names and
fields in the local configuration directory. Keep secrets out of workload inputs. A queued
submission must be fully resolved. Remote profile or environment selectors, staged files
and shell credentials (including `--forward-gh-token`) cannot be queued.

Only use `--direct` with a trusted target on a private network. The CLI can send selected
credentials to it without a separate prompt. Discovery reports available login lanes and
connection fields. A compatible target login can satisfy an implicit provider default.
For each named connection the CLI uses explicitly supplied fields, a complete target
connection or the submitting account's saved connection. A partial set cannot be combined
with another source. For example, save the required OpenAI and Anthropic credentials
with `zeroshot connection set` and omit them from the submitting shell to queue a mixed run.

Dispatch reads only those saved fields from the original store. Rotation takes effect on the
next attempt. Offline planning uses the registration's last successful inventory. Dispatch
checks live capabilities before sending. If the selected connection or login disappears,
restore it and run `zeroshot target queue list` to retry. The CLI never switches a pending
job to a replacement registration or a different credential source. A lost receipt stays
unconfirmed until resolved. When a replay identifies a different accepted run, the list
reports its `acceptedRunId`. Hosted targets manage their own queues.

## Execution discovery

Direct discovery can include `extensions.execution_capabilities` with
`kind: openengine.execution-capabilities/v1`. It describes the same backend, policy-filtered
login lanes, connection fields, workload support and per-attempt resources as a
[registered greeting](registered-target-protocol.md). The optional `slots` field is configured
capacity. Only admission determines whether a slot is free. Older targets without the extension
provide no implicit credential inventory. Direct listeners never expose authenticated upstream
grants. A contained target can offer a configured image login. Kubernetes workers offer neither
the coordinator's logins nor its named connections.

## Wire compatibility

Clients and targets implement `openengine.cluster/v6` at OECP initialization and
`zeroshot.hosted-runs/v6` for run operations. The discovery envelope is
`zeroshot.native-v2-target/v7`. Affected HTTP writes advertise version-specific URLs;
obsolete write URLs return an upgrade problem before admitting work or publishing files.
Initialize before any OECP operation, including the first message or concurrent writes.

Upgrade the shared contracts, clients, targets and hosted gateways together. Incompatibility stops
before effects. Stored ledgers use storage-specific readers and retain independently known facts.

All public operations use the original submission `runId`. Mutation receipts contain only that
identity. The authority selects and guards the current execution. Questions use `requestId`,
checkpoints use `checkpointId`, and logs or attach may select an actual execution ID. Stream
positions are opaque and run-scoped; pass them back unchanged. A removed replay suffix requires
reset, while a retained position continues strictly after its event.

Named answered requests return the exact accepted `{signals, output}`, `answeredBy` and
`answeredAt`. The host supplies `answeredBy` with a nonempty `kind`, a `displayName` and an
optional opaque `id` scoped to that kind. A `run` requires its logical run ID. A `person` or
`service` can omit the ID, and `unknown` has none. Readers preserve unfamiliar kinds and
display their label. Identity references grant no access. Local callers without person identity display “Unidentified local
caller”; legacy unknown attribution displays “Answerer unknown.” Identical authorized retries by
the same question ID return the original success; conflicting answers fail without new work.
Caller-supplied attribution and retired physical selectors are invalid.

Active execution `startedAt` and watch notification `recordedAt` are Unix
milliseconds when known. Python users upgrade the native client by upgrading the
`the-open-engine-zeroshot` wheel.

## Discovery and sizes

Targets advertise their enabled harness/provider pairs through the
`openengine.runtime-harnesses/v1` discovery extension. The CLI checks every selected lane before
requesting an access token or submitting a run or profile, and the target enforces its catalog
again during admission. Older targets without this extension accept only the established core
harnesses through client preflight.

A target that can run [script steps and verifiers](runtime-plan.md#script) advertises
`extensions.script_bindings` as `{"kind":"openengine.script-bindings/v1"}`. The CLI checks this
marker for named script runs, including `--validate-only`. A script with `effect` remains local.

Targets that can run an [independent postmortem](../guides/active-memory.md#use-an-independent-model)
advertise `extensions.postmortem_runtime` as `{"kind":"openengine.postmortem-runtime/v1"}`.
The CLI requires this exact marker when a runtime supplies `globalAgents.postmortem.runtime`,
including profile runs, validation and runtime replacement on resume. Saving a reusable profile
does not require the host to execute its scripts or independent postmortem. Automatic selection
and `sourceNode` still work with earlier targets.

Sizes are target-owned identifiers of 1–128 non-control Unicode characters. A target advertises
its catalog through `extensions.run_size_catalog`:

```json
{
  "kind": "openengine.run-sizes/v2",
  "default": "standard",
  "sizes": [
    { "id": "standard", "description": "4 vCPU, 16 GiB RAM, 128 GiB disk" },
    { "id": "big-box", "description": "32 vCPU, 128 GiB RAM, 1024 GiB disk" }
  ]
}
```

List a named target's identifiers and descriptions with `zeroshot target sizes NAME`.
The default output is a table that wraps to terminal width; add `--json` for the structured catalog.
Hosted targets may return the current organization's enabled catalog through authenticated discovery.

The CLI and SDK forward an explicitly requested identifier unchanged. They do not maintain size
names or reject a request because a discovery list is missing, empty, or stale. The target decides
availability and rejects unsupported or disabled sizes. The target uses the first non-null size from
the runtime, the selected environment, and its own default. It validates that choice and stores
the concrete size in the accepted runtime. Requests retain their original
identity, so an exact retry still returns the accepted run after a catalog/default change.

An empty catalog offers no sizes and has no default. Local execution and `target serve` offer `host`,
which uses the current host's CPU, memory and storage. Private capsules preserve the concrete size
already admitted by their host. The descriptor extension uses its own key so older string-based size
advertisements cannot break unrelated discovery operations. Size is shared by the graph's agents,
independently of their harness/provider lanes; zeroshot defines no AWS shapes or billing prices.

Official local builds include contributed adapters; Platform and the default target image enable
only core adapters. See [Harness adapters](../project/harness-adapters.md) for availability and
provider support.

## Managed MCP

A target that supports remote Streamable HTTP servers advertises `extensions.managed_mcp`.
For example, a target qualified for filtered tool lists on Codex can advertise the following
extension.

```json
{
  "kind": "zeroshot.managed-mcp/v1",
  "harnesses": {
    "codex": { "toolFiltering": true }
  }
}
```

A missing marker or harness rejects [managed selections](runtime-plan.md#mcp-servers-and-tools).
A harness with `toolFiltering` set to false accepts only the explicit `"*"` selection. The same
checks apply to replacement runtimes. Checking the marker does not authorize an account.

Embedded hosts opt in through `ProductionHostingConfig.mcp_resolver`. Resolve the expanded
`RuntimePlan::mcp_requirements()` against preauthorized task data, including each node's tool
selection. Supply one `McpEndpoint` per requested key with the HTTPS proxy URL, an optional
run-scoped bearer handle and the tool names from authenticated discovery. Reject stale or
unavailable grants. Lookups must be idempotent and fast because admission and allocation can
both request a snapshot. A restored task needs its own current bindings.

The host owns consent, token refresh, revocation and upstream authentication. Keep upstream
credentials out of profiles, bindings and command lines. The standalone target has no managed
resolver by default. See the [adapter checks](../project/harness-adapters.md#managed-mcp-tests)
before enabling a new harness version.

## File workspaces

Targets supporting source-free execution advertise
`extensions.run_workspaces: {"kind":"openengine.run-workspaces/v1"}`. Clients require that exact
marker before sending a workspace run, including a saved-profile selector request. Both ordinary
submissions and saved-profile runs accept `"workspace":{"placement":"managed"}` in place of a
Git source. Omission retains repository mode. Targets reject local folder paths and in-place
placement; local runs also support `"placement":"in_place"` with their exact selected folder.

The optional `seeds` array contains target-file selections. Inputs are pinned at acceptance under
the submission key, so retrying after a lost acknowledgement keeps the same bytes. Each selection
lands at its basename in the fresh root, with folders preserving their descendants and empty
folders. Duplicate or unrepresentable root names fail admission. Local `copyRoot` instead freezes
the selected working folder's contents at the new root. These forms require managed placement.

Validation follows saved-profile expansion and rejects Git delivery, Git source options and
environment `contextRepositories` before source access or allocation. Setup/startup remain owned
by the run environment; inputs are installed before startup. Status and history carry workspace
identity independently of the optional Git source. Workspace runs use graph memory only.

For CLI examples and recovery behavior, see [File workspaces](../concepts/execution.md#file-workspaces).

## Saved-profile imports

A host that expands saved-profile dependencies during its existing profile-run operation may
advertise this independent optional discovery extension:

```json
{
  "saved_profile_imports": {
    "kind": "openengine.saved-profile-imports/v1"
  }
}
```

The marker contains only `kind`. Its absence or a different kind keeps imported saved profiles
unsupported by the CLI. It adds no routes and changes no compatibility versions, profile
selectors, authentication or submission identities. The CLI fetches the selected parent's preview,
checks this capability, then sends the existing `RunProfileRunRequest` with its `profile` selector.
It never fetches child profiles or sends expanded bodies. Profiles without imports keep their
existing behavior. Authored inline graphs and local profiles with imports still require local
execution. `--validate-only` refuses remote imports because complete validation requires host
admission; it does not report an unresolved dependency graph as valid.

Hosts use `zeroshot_engine::native_v2_admission::profile_expansion::{expand_profile_imports,
ProfileExpansionError}`. The typed function takes the authored parent `GraphSpec`, `RuntimePlan`,
its optional root `RunProfileName` (supply it for a saved parent), and a synchronous read-only
catalog lookup. For example, with a host-owned `BTreeMap<RunProfileName, (GraphSpec, RuntimePlan)>`:

```rust
let (graph, runtime) = expand_profile_imports(
    parent_graph,
    parent_runtime,
    Some(&parent_name),
    |name| Ok(catalog.get(name).cloned()),
)?;
```

Resolve and authorize the parent selector and every dependency from **one immutable snapshot** in
the parent's scope. Unqualified same-scope names are sufficient; storage and authorization remain
host responsibilities. Do not assemble a catalog from successive mutable remote reads or accept
client-supplied `body`/`initialInput` expansions. The helper rejects supplied expansions, missing
profiles, cycles, incompatible child policies and expanded node/depth/import-byte limits. It
preserves input bindings and child schemas, qualifies node/control/worker/network identities
deterministically, and materializes each agent's effective lane relative to the parent runtime.
The local profile store uses this same linker while preserving its raw stored-byte limit.

After expansion, apply the host's usual provider-access materialization, runtime catalog, connection
selection, graph/input verification, delivery policy and admitted-definition byte limit before
allocating a run. Persist the expanded graph and runtime as the admitted/recovery definition; retain
authored references in profile storage and editors. The helper does not perform admission or grant
authority. Advertise the marker only when the profile-run handler follows this contract, including
when callers bypass the CLI. Existing MCP tool definitions and shared skills need no changes;
hosted services adopt the helper and capability with their native dependency update.

## Hosted workspace checkpoint opt-out

`RuntimePlan.workspaceCheckpoints` defaults to `true`. A compatible named target may explicitly
allow `false` per run with this independent discovery extension:

```json
{
  "workspace_checkpoint_opt_out": {
    "kind": "openengine.workspace-checkpoint-opt-out/v1"
  }
}
```

The strict marker contains only `kind`. It does not change `openengine.workspace-checkpoints/v1`,
recovery routes, wire versions or authentication. Missing or different versions retain refusal.
New CLI clients check it before resolving access tokens or sending run/profile bodies; an older
client still refuses opt-out. The Python SDK forwards `UniformRuntime.workspace_checkpoints=False` or an exact runtime
containing `workspaceCheckpoints: false` through its bundled CLI and therefore needs the matching upgraded CLI too.

Host integration uses these Rust APIs:

- Set `ProductionHostingConfig.workspace_checkpoint_opt_out = true` **and** install
  `workspace_storage: Some(Arc<dyn HostedWorkspaceStorage>)`. Both are required; defaults and
  `zeroshot target serve` continue to require checkpoints. The production factory installs trusted
  admission policy and advertises the marker. Gate any public hosted gateway's advertisement and
  admission on the same host policy, using `TargetDiscoveryDocument::with_workspace_checkpoint_opt_out()`.
- For host-owned profile validation, set
  `NativeV2AdmissionContext.hosted_workspace_checkpoint_opt_out = Some(enabled)` and use
  `NativeV2Admission::validate_profile_with_context`. Production run admission applies that policy
  independently, even when a client bypasses discovery. `None` retains local admission semantics.
- `HostedWorkspaceStorage::prepare` receives the admitted boolean as
  `HostedWorkspaceRequest.workspace_checkpoints`. When false, skip workspace restore/snapshot
  preparation and return a host-owned `RunCheckpointStore` that retains metadata without copying
  workspace bytes. The existing lifecycle still calls `enter` at engine boundaries, `finish` on
  failure, and `discard` after success. Preserve durable execution/final histories, output, comment
  publications and delivery receipts independently, including after `discard`. Conversation capture
  is skipped by the supervisor. Do not couple final history publication to a workspace backup.
- For the template catalog (Cargo feature `workspace`), use
  `workspace::catalog_with_checkpoint_policy(&harnesses, enabled)`. True preserves code-review's
  supplied `workspaceCheckpoints: false`; existing `catalog()` and `catalog_with_harnesses()` keep
  checkpoint defaults enabled for legacy consumers. `profile_setup[_with_harnesses]` preserves
  the selected setting while materializing contained provider access.

Opted-out hosted graphs reject every request or wait node, including nested groups and expanded
profile imports, even on an unreachable authored path. These nodes can require persisted
continuations or suspension. Manual suspension and recovery are also refused for such runs.
In-run conversation reuse still works, but conversations cannot be restored across runs without
snapshots. Ordinary history, outputs, usage and logs remain available.
Local checkpoint opt-out, restart on the retained checkout and explicit discard continuations
retain their existing behavior.

Use matching release versions of the runtime and protocol crates, target and gateway, and CLI and
Python clients. Advertise opt-out only when admission, storage and catalog policy agree.

## Local workspace and authentication

Omit `--target` to work in an existing local folder. `--cwd FOLDER` selects the folder for one run;
the default is the invoking folder. Input, graph, runtime, and environment file arguments remain
relative to the invoking folder. A folder inside a Git checkout resolves to its canonical checkout
root. Resume uses the original stored workspace.

A run without Git delivery also accepts plain folders, remoteless repositories, detached checkouts,
and unborn repositories. zeroshot starts a detached controller and keeps the ledger under the local
state directory, where later CLI invocations can list, watch, or stop the run. It does not initialize
Git to run in a plain folder.

The workspace and active zeroshot state directory must be disjoint, including symlink aliases.
If either contains the other, select another folder or set `ZEROSHOT_STATE_DIR` outside the workspace.
Existing inactive state folders do not impose a separate admission rule. Disjoint workspaces can
run concurrently. Aliases share one lease; a folder and its subtree cannot run at the same time. Reusing a submission key for
another folder returns a conflict rather than a run from the first folder.

Local execution is the only mode that mutates the caller's existing folder; each selected
installed harness runs as the current user. A plan with
[per-node lanes](runtime-plan.md#per-node-lanes) needs every lane's CLI installed. The
adapter declares whether its lane can reuse the CLI's native login; otherwise it needs the provider's
[connection values](runtime-plan.md#connections). Declared credentials take precedence
over native login state. Before the controller starts,
`zeroshot run` and `zeroshot resume` check that each lane's executable is on `PATH`; they do not
check login state, so a missing login fails at that lane's first turn.

### Local Codex

Local Codex runs with `provider: "openai"` use the model provider and transport configured in the
user's Codex configuration, including OpenAI-compatible proxies such as LiteLLM. zeroshot supplies
the runtime's model and any explicit reasoning effort, but leaves web search and sandbox network
access to Codex's configuration. Explicit `openrouter`, `bedrock`, `foundry`, and `gateway` selections configure
those providers; hosted targets use their own isolated provider setup.

### Local Claude

Local Claude runs use the current user's home and `CLAUDE_CONFIG_DIR`, when set. Local runs
also inherit the shell's endpoint variables, including `OPENAI_BASE_URL`
for Codex and `ANTHROPIC_BASE_URL` for Claude. Declared connection values take precedence over these
shell defaults. Hosted adapters receive declared connection values without inheriting the host's
shell settings. Explicit gateway selections use their `GATEWAY_BASE_URL` connection value. Local
`anthropic` runs also inherit Claude's shell provider-selection flags. Explicit `openrouter`,
`bedrock`, `foundry`, and `gateway` selections retain their provider setup and reject declared transport flags
that would route to an incompatible provider.

For Copilot login, provider configuration and token refresh, see [GitHub Copilot](#github-copilot).

### Local Pi

Local Pi runs use the current user's `~/.pi/agent` for a `pi/anthropic`, `pi/openai`, `pi/github` or
`pi/google` lane, which reuses a stored Pi login. Any other Pi lane, a declared credential, or a caller-owned endpoint
instead receives a private agent directory so no ambient catalog or credential is inherited. A
declared or ambient `ANTHROPIC_BASE_URL`, `OPENAI_BASE_URL`, or `OPENAI_API_BASE` becomes a Pi
provider override that keeps that provider's own protocol, and `pi/gateway` carries
`GATEWAY_BASE_URL`, `GATEWAY_API_KEY`, and an authored `GATEWAY_API` wire protocol. Pi exposes no
permission control, so Pi runs add no bypass flag; containment remains the boundary.

### Permissions and process context

The local target intentionally has the same-user trust boundary as running the harness CLI directly:
native config, user files, and credential-store access remain subject to that harness's own sandbox
and tool policy. zeroshot transfers the invoking shell through a private, one-shot bootstrap and
deletes it before the controller performs run effects; the detached controller itself receives only
minimal platform environment. A later local CLI startup removes a bootstrap orphaned beyond the
controller handoff window. This snapshot is never written to a run ledger or sent to a hosted target.

Hosted Codex and Claude workers and verifiers always run with
`--dangerously-bypass-approvals-and-sandbox` or `--dangerously-skip-permissions`, respectively.
zeroshot does not inspect the harness's native permission policy for hosted turns; the disposable
capsule is the isolation boundary.

Local Codex and Claude workers and verifiers use those flags only when no permission policy is
configured. Before each local turn, zeroshot queries the harness's resolved settings without sending
a model prompt. Explicit approval, sandbox, permission rules, and managed restrictions take
precedence, so zeroshot adds no bypass flag in those cases. Claude shell permission controls are
inherited locally too. If inspection fails or the CLI does not support it, the harness keeps its
native permission behavior. Inspection adds one CLI startup per local turn and is bounded to sixty
seconds. Whenever inspection is unavailable, for example because the CLI cannot start, exits early,
returns an error or an incomplete or oversized answer, or exceeds the sixty seconds, `zeroshot logs`
shows an error-level line for that node naming the harness and a bounded, redacted cause, and
stating that zeroshot is continuing without its automatic permission bypass. That line does not
change the node's outcome: the turn still runs with native permissions and its own result decides
success. Native overrides and configured policy are not inspection failures and are not reported.
The probe must finish cleanup before the model turn starts; unconfirmed cleanup stops the run and
identifies configuration inspection in its diagnostic. Inspection does not rewrite settings files,
though the CLI may update its own startup state.

When a Claude Code result reports tool calls that its permission settings or hooks denied, in local
or hosted runs, `zeroshot logs` shows an error-level line for that node with the denied tool names
and counts, never the calls' inputs. Denied calls do not change the node's outcome: its result and
the graph's verifiers decide.

### Reviewer access

Every agent verifier node, including those in custom profiles, uses the same permission handling as
workers. zeroshot automatically adds instructions to inspect without modifying source, tests,
configuration, or other material under review or implementing repairs. Verifiers may run checks and
create temporary files and generated artifacts, and must report failed or unavailable checks accurately.
The built-in acceptance verifier also tries to run the repository's pre-commit checks and reports
the results.

Local and hosted verifiers operate directly on the candidate: the restriction on edits is instruction
guidance, not a filesystem boundary. Hosted nodes share the prepared workspace and its owner identity.
They retain separate session homes and process cleanup markers, so ending one node does not terminate
another node or the run's startup services.

### Host context

Hosting applications can supply nonsecret machine facts and operating guidance through
`ProductionHostingConfig.agent_context`, using an `AgentContextProvider`. zeroshot samples this
context before every agent execution, including resumed attempts and auxiliary agents, and adds
it to the prompt for every harness. The context is transient: it does not change the saved graph,
runtime plan, or durable invocation. Local and direct targets attach no host context by default.

### Codex search and provider configuration

zeroshot controls the response format and session continuation. Web search follows Codex's
configuration: by default it uses live search with full access and cached search otherwise. For local
runs, an explicit `web_search="cached"` prevents zeroshot from adding bypass because Codex can
otherwise promote cached search to live search under full access. Hosted turns always use maximum
bypass inside the disposable capsule, so Codex may promote cached search to live. Command network
access follows the selected sandbox policy locally; hosted command isolation comes from the capsule.

For local Codex, zeroshot reads the active provider's `env_key` and environment-based header names
from Codex's resolved configuration, then forwards only those values from the invoking shell to the
model process. This lets custom OpenAI-compatible gateways keep using their existing Codex setup.
Declared connection values take precedence, and a declared `OPENAI_API_KEY` remains available under
that name. zeroshot also supplies `CODEX_API_KEY` for native OpenAI authentication when needed.
Values discovered from local configuration are not persisted or sent to hosted targets. See
[Runtimes and connections](../concepts/runtimes-and-connections.md).

## Antigravity

Local Antigravity runs use the current user's home: the Google sign-in saved in the system
credential store, and the settings, rules, skills and MCP servers under `~/.gemini`. Without a
declared connection Antigravity authenticates the way that user set it up. A declared
`GEMINI_API_KEY` selects the Gemini API for the run through a session-only setting and outranks an
ambient key; nothing is written to the user's settings. An ambient `GOOGLE_GEMINI_BASE_URL` is
preserved. Conversations of local runs are stored with the user's own under
`~/.gemini/antigravity-cli`. Every launch sets `AGY_CLI_DISABLE_AUTO_UPDATE=true`, so
Antigravity does not update itself during a run.

Contained targets give every node session a private home, require the `google` connection's
`GEMINI_API_KEY`, grant every tool permission inside the disposable capsule and run the image's
pinned `agy` release. That home also holds the hook that hands each model call the memory
lessons selected since the previous one and the steers due by then.

## GitHub Copilot

Copilot's `github` lane uses your GitHub user identity and Copilot entitlement. Local runs on that
lane reuse the login stored by `copilot login` in `COPILOT_HOME` or the system credential store. Ambient
`COPILOT_GITHUB_TOKEN`, `GH_TOKEN`, or `GITHUB_TOKEN` values stay in private RPC and are excluded
from agent tool environments. For a contained target, store a user OAuth token or fine-grained
personal token with Copilot Requests permission in the `github` connection's
`COPILOT_GITHUB_TOKEN` field. A GitHub App installation token is not the user-backed route.

Local Copilot runs use the current user's `COPILOT_HOME` and system credential store. Ambient
`COPILOT_GITHUB_TOKEN`, `GH_TOKEN`, or `GITHUB_TOKEN` values are selected in native precedence and
sent through private RPC rather than the Copilot process or its tools. Copilot endpoint, proxy,
certificate, and custom-provider environment settings are inherited locally. Static BYOK endpoint,
credential, header, wire, and model-mapping settings are materialized into the private Copilot RPC
session and removed from agent tool environments. `COPILOT_PROVIDER_API_KEY_COMMAND` crosses the
singular private provider contract, which lets the pinned CLI refresh rotating keys for each request.
Eligible helper-only invoking-shell fields are all marked through Copilot's `--secret-env-vars`, so
they remain available to the internal provider command but are not inherited by agent shell or MCP
environments. Runtime, auth, provider, and parent-process loader controls are excluded.
That filtering is not a separate OS identity boundary against adversarial same-UID processes.
A bounded `COPILOT_PROVIDERS_CONFIG` or default `COPILOT_HOME/providers.json` registry crosses as
protocol provider/model values because the headless server does not import that path into sessions;
a nonempty registry wins over legacy provider variables. An explicit declared token suppresses
ambient BYOK and offline controls. Declared endpoint and credential fields cannot accidentally retain
ambient credentials for a different route. The runtime model remains the process-level registry
selection while provider `modelId` capability and wire-model mappings stay intact. A registry
command translated to the singular RPC contract uses its authored `modelId` as that session's model.
Contained targets use a private Copilot home and require the canonical `COPILOT_GITHUB_TOKEN`
connection instead.

```json
{ "harness": "copilot", "provider": "github", "model": "auto" }
```

Model IDs pass unchanged to the Copilot process. When a registry entry with `apiKeyCommand` must use
Copilot's singular provider contract, its authored `modelId` becomes the RPC session model and its
authored `wireModel` still names the provider request model. zeroshot uses headless RPC schema output
and validates each response locally, allowing at most two correction turns in the same session.
The target image already includes the native Copilot CLI.

Hosted connection resolvers may additionally declare `COPILOT_GITHUB_TOKEN_EXPIRES_AT` (Unix
seconds). Copilot then requests credentials through the resolver throughout a long execution.
The callback must match `COPILOT_GH_HOST` (or `GH_HOST`) when configured. The resolver must return a
refreshed token with more than one hour remaining. Static tokens
without expiry metadata are supplied once when each provider process starts.

## Workspace export protocol

Hosted targets can advertise workspace downloads independently of resume/checkpoints. Add this
outer discovery extension alongside the existing `hosted_runs` extension:

```json
{
  "workspace_export": {
    "kind": "openengine.workspace-export/v1",
    "route_template": "/native-v2/runs/{run_id}/export-workspace"
  }
}
```

`TargetWorkspaceExportDiscovery` is the authoritative Rust type. The extension object is strict;
unknown outer extension keys remain compatible with older clients. Do not add export fields to
`zeroshot.hosted-runs/v6` or `openengine.hosted-workspace-recovery/v1`. Export requires the exact
kind above; an absent or unfamiliar kind disables it without a fallback operation.

The route uses the same-origin `hosted_runs.base_url`, including any installation path prefix,
just like hosted recovery routes. It must contain exactly one `{run_id}` path segment, no other
variables, query, fragment, traversal, or origin. The client escapes the run identity as one segment
and never follows redirects.

The client sends an authenticated POST with `Accept: application/x-tar`, `Cache-Control: no-store`,
and a strict JSON `RunExportWorkspaceParams` body:

```json
{ "runId": "RUN_ID", "fromCheckpoint": "CHECKPOINT_ID" }
```

Omit `fromCheckpoint` for the latest retained workspace. Path and body run identity must agree.
Checkpoint IDs select entry snapshots and remain opaque. The server owns authorization, retention,
checkpoint selection and storage/decryption credentials. The request accepts no storage URLs,
paths, repository prefixes or export filters. Existing hosted OAuth session organization selection
and API-key `X-Zeroshot-Organization` handling apply unchanged.

Success is `200 OK`, `Content-Type: application/x-tar`, `Cache-Control: no-store`, with raw streamed
tar bytes. HTTP/1 transfers need a Content-Length without Transfer-Encoding, or a single chunked
transfer coding (case-insensitive). Transfer-Encoding takes precedence over Content-Length;
the CLI rejects unsupported codings. Close-delimited responses cannot prove exporter success and
are rejected. See [RFC 9112 framing](https://www.rfc-editor.org/rfc/rfc9112.html#section-6.3).
HTTP/2 uses its native stream completion. The server must finish HTTP framing only after its
exporter exits successfully and retained-state availability
is rechecked. An exporter/storage failure after bytes were emitted must abort the transfer, even
when those bytes already form a complete tar. Failures before streaming use the existing bounded
`TargetHttpProblem` response and a non-success status.

The client consumes the entire transfer before publishing a private file without replacement;
HTTP/body errors, truncated framing and cancellation remove temporary output. It does not trust a
server filename, extract files, resume a run or receive storage keys. This is an HTTP streaming
contract, not a new OECP method. The generated protocol schema includes its request body.

## Hosted run-wide recovery v2

Discover `extensions.hosted_workspace_recovery.kind` before reading recovery status, choosing a
physical head or enumerating checkpoints. `openengine.hosted-workspace-recovery/v1` uses native
payloads; v2 delegates run-wide selection and operation replay to the host.
`openengine.hosted-workspace-recovery/v2` uses the same advertised routes with
`HostedRunResumeParams` and `HostedRunCheckpointsResult`. Overall native discovery, hosted-runs and
OECP versions stay unchanged. Missing/unknown recovery capabilities refuse recovery before writes;
a failed or ambiguous v2 response never causes a v1 retry. Workspace export remains independent.

A public `runId` is permanent. Parts identify private executions, not additional public runs.
V2 checkpoints form one ordered, paginated inventory of surviving graph history. IDs are stable and
never reused. Rewinding to C1 removes C2/C3 from that history; later progress can create C4 and a
later intentional rewind can select C1 again. Removed or stale selections fail without substitution.
Operational logs, usage and delivery receipts may retain evidence outside surviving graph state.

Generic v2 recovery sends, for example:

```json
{
  "runId": "R",
  "operationKey": "caller-retained-key",
  "from": { "kind": "checkpoint", "checkpointId": "C1" }
}
```

Omit `from` for server selection: latest eligible failure point or the held state of an eligible
pause/due wait. `from.kind=restart` selects the original graph entry. The authority selects the current execution; clients keep using the original run ID. Receipt lookup for the identical operation key
and request precedes head/eligibility preconditions, including after the run advances. A lost
rewind reply followed by C4 and an identical retry must preserve C4. A new key is a deliberate new
operation; reusing a key for another request is rejected. The CLI prints its generated key before
the first write, or accepts `--operation-key`. The Python SDK requires a caller-retained
`operation_key` on v2 and refuses omission before writing, so a lost native response cannot hide it.

Addressed answers use the same route with `from.kind=answer`, `requestId`, `signals` and `output`,
without a generic operation key. The gateway owns request resolution across handoffs, expiry,
eligibility and the caller's winning receipt. A resolved request by itself is insufficient evidence
that this caller's answer won. The authority retains stale-write preconditions internally. Private file staging,
runtime replacement and authenticated credential selection retain their existing contracts.
Success receipts contain `runId`; validate it against the original handle.
No compatibility adapter for old clients on a v2 host is provided.

### Engine and history host interfaces

`RunCheckpointStore::prepared_root` is C0: after original file-input staging and startup, before the
first node. The host retains the original admitted graph, input values, workspace and mutable-input
bytes. Root restart admits that original definition. Recovery returns
`HostedWorkspace::workspace_prepared` for retained or restored bytes; the engine skips original input
materialization and runs startup again. Checkpoint opt-out keeps the current workspace and takes zero snapshots.
Graph selection keeps the exact current workspace unless file discard is explicit.
`extensions.workspace_preservation` with kind `openengine.workspace-preservation/v1` admits
`discardWorkspaceChanges` on native and hosted resume payloads. Send the field only after discovery;
false keeps the current workspace, true restores selected files or C0 at root. Refuse an unsupported
keep choice before mutation. `extensions.run_history_timeline`, kind `zeroshot.run-history-timeline/v2`,
uses the existing bounded list/detail/page route-template shape for canonical envelopes. Forward
those envelopes intact, including `historyRevision` and opaque positions; never reconstruct them
from the physical v1 routes after a canonical error.

At the settled pre-node hook, `enter_settled` receives `SettledCheckpoint` with the exact inclusive
ledger cursor, boundary and complete durable execution seed. That prefix includes structural/control
progress. No provider is active. The host must reuse a restored selected boundary until actual graph
progress; importing prerequisites into another physical ledger is not progress. Private forward
snapshots for parked parallel/map branches remain private. Storage transactions, admission,
authentication and immutable snapshot references are host responsibilities.

`native_v2_observability::history::timeline::RunHistoryTimeline` projects authenticated surviving
ledger ranges. Each range includes private `partId`, exclusive `afterCursor`, inclusive
`throughCursor`; these remain internal authorization/stream keys. Stamp the shared viewer's
list/detail/pages with `historyRevision` and opaque run-scoped positions. Keep ranges private. Increment the monotonic revision on
rewind before the next execution starts. Send `event: history_revision` with
`data: {"historyRevision":2}` on an open history stream even while that execution is queued.
The shared viewer immediately aborts old reads, drops old buffers and invalidates saved playback,
then reloads surviving ranges under the same run URL. The implicit queued head serves an empty,
complete page with collecting observation at its initial cursor, so pagination can finish and live
observation can attach before its ledger exists. Steps keeps original surviving transcripts;
Graph projects only the surviving graph state. Profile/environment names remain recorded launch
values. The interface adds no action buttons. V1 histories remain readable but their part links do
not prove a canonical rewind boundary.

These contracts are verified with frozen v1 and v2 fixtures. They do not imply that a deployed host
advertises v2; tools must inspect the deployed discovery/tool schema.

## Resource resolution before submission

A target advertises `extensions.resourceResolution` with kind `openengine.resource-resolution/v1` and
its resolution endpoint. A client posts a `ResourceRequest` containing the HTTPS resource `url`, the
graph's `input` schema and optionally `connection`, `submissionKey`, `branch` or `revision`. Branch
and revision select an issue's checkout. A PR supplies its own immutable comparison. The result
contains the canonical `url`, resource `kind`, projected `initialInput`, optional `source` and `warnings`.
The CLI combines disjoint authored fields with that projection before applying the complete input schema.

An embedded host receives the authenticated principal and tenant at `TargetControllerFactory::resolve_resource`.
It selects the authorized connection in that scope and passes its private values and operator network
settings to `native_v2_review::resource::resolve_connection`. `ResourceNetwork` accepts the host’s
proxy and CA settings or a DNS resolver that vets the addresses used for direct connections. The
host must also authorize literal IP endpoints and configure any proxy to enforce its egress policy.
Hosts can call `resource_origins` with the installation fields to obtain the credential field,
its authenticated HTTPS origins and any additional anonymous verification origin. This includes
the API hosts derived from GitHub Enterprise Cloud and Azure DevOps Services installations.
A host accepting keyed requests must retain
the result for retries within that authority. `source.comparison` travels with the run even when the graph
has no publisher. Git transport uses the source connection. Nodes select their own write credentials.
The original GitHub task-resolution extension continues to serve clients using its request and response.
[Resource request schema](https://github.com/the-open-engine/zeroshot/blob/main/protocol/openengine-cluster/v1/resource-request.schema.json) · [Prepared resource schema](https://github.com/the-open-engine/zeroshot/blob/main/protocol/openengine-cluster/v1/prepared-resource.schema.json)

A target implementing destination-bound issue and comment nodes advertises `extensions.resourceDelivery` with kind `openengine.resource-delivery/v1`. Clients check this before collecting connection fields. The host provides the native node with exactly its declared fields at execution and uses a durable publication store across controller restarts. Source-independent writes also work in file workspaces. [Delivery bindings](runtime-plan.md#issue_delivery)

## Manage registered runners

Use `zeroshot runner` to manage machines that execute work for a hosted target.
The commands use your human login on `platform` by default. Pass `--target NAME`
to select another configured host that advertises runner management. If
`ZEROSHOT_API_KEY` is set, unset it before using these commands. To inspect
the local names that you can pass to `--target`, use `zeroshot target list`.

```sh
zeroshot runner register laptop
zeroshot runner list
zeroshot runner show "$RUNNER_ID"
```

Registration prints a private, single-use command. Run it on the machine you
want to connect. Keep the separate restart command for later. For mounted
secrets and persistent storage, see [Register an outbound runner](#register-an-outbound-runner).
After the first connection, use the registration UUID in a
[saved environment](environments.md) to route runs to that machine.

By default a runner accepts only your personal work and must be online to
receive new submissions. An organization owner or administrator can register
a shared runner. Use an account whose files and logins are safe for everyone
who can submit work. This example also lets the controller queue submissions
while the runner is offline after its first connection.

```sh
zeroshot runner register build-machine --scope org --allow-offline
```

The controller keeps capacity reserved if a runner disconnects during a run.
By default it waits indefinitely. To fail a lost run automatically, set a
positive whole number of hours. The timer starts at loss of contact and resets
on reconnect. A shorter timeout can affect already lost runs immediately.

```sh
zeroshot runner set "$RUNNER_ID" --lost-timeout-hours 1
zeroshot runner set "$RUNNER_ID" --lost-timeout-hours never
```

You can also set the timeout during registration. Automatic failure releases
capacity but **cannot stop the process**. Check the machine before repeating
work with side effects. To resolve a lost run yourself, first verify that the
process has stopped and cannot start later. Use the run UUID in the lost runs section of `runner list`,
including for revoked runners.

```sh
zeroshot runner resolve "$RUN_ID" --confirmed-stopped
```

If a connected runner reports no record of an attempt that can no longer be
retried, the same manual confirmation is available. The automatic timeout only
counts time without contact.

Finish or cancel queued and active work before rotating credentials. Rotation invalidates the old
credential and prints a fresh enrollment command. Keep the same storage.
Omit `--rotate` from the printed command if the runner never enrolled.
Revocation permanently disables the registration, fails queued runs and may leave processes
running on the machine.

```sh
zeroshot runner rotate "$RUNNER_ID" --confirm
zeroshot runner revoke "$RUNNER_ID" --confirm
```

All runner commands support `--json`. List and show return `enabled`, `targets`
and `unresolved`. Show filters both lists to one registration UUID. Register
and rotate return `targetId`, `expiresAt` and the secret `enrollmentCode`.
Keep that output out of logs.
