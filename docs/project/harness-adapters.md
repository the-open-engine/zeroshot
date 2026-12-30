---
description: 'Available harnesses, local and target support, and the contract for contributed adapters.'
---

# Harness adapters

Official local builds include every adapter below. Install each native CLI separately for local use.

| Harness ID    | Providers                                                                                      | Distribution |
| ------------- | ---------------------------------------------------------------------------------------------- | ------------ |
| `codex`       | `openai`, `openrouter`, `gateway`, `bedrock`, `foundry`                                        | Core         |
| `claude`      | `anthropic`, `openrouter`, `gateway`, `bedrock`, `foundry`                                     | Core         |
| `copilot`     | `github`, `openai`, `anthropic`, `openrouter`, `gateway`, `bedrock`                            | Core         |
| `pi`          | `anthropic`, `openai`, `openrouter`, `gateway`, `bedrock`, `github`, `google`                  | Core         |
| `antigravity` | `google`                                                                                       | Core         |
| `opencode`    | `openai`, `anthropic`, `openrouter`, `bedrock`, `gateway`, `github`, `opencode`, `opencode-go` | Contributed  |
| `hermes`      | `openai`, `anthropic`, `openrouter`, `gateway`, `github`, `bedrock`                            | Contributed  |

Each adapter owns its CLI version range. Local `run`, checkpoint `resume` and ACP sessions check
all agent lanes before any node starts, using the captured launch search path and native environment.
Each distinct executable is probed once. Local probes use the earlier of their own 60-second limit
and the controller's remaining preparation budget (`ZEROSHOT_PREPARATION_TIMEOUT`, 600 seconds by
default), shared with checkpoint restoration and runtime composition. Expiry cancels preparation,
confirms helper process-tree cleanup and refuses admission, even after a successful late response.
Workspace replacement finishes once begun; the CLI's extra stop grace allows cleanup only.
ACP retains an independent 60-second limit per probe. An older, incompatible or unreadable version
is refused with the lane, executable, reported version, supported range and installation step.

| Harness       | Minimum | Tested  | First unsupported release | Basis                                                    |
| ------------- | ------- | ------- | ------------------------- | -------------------------------------------------------- |
| `claude`      | 2.1.310 | 2.1.353 | Open                      | Per-result usage and stopped-subagent fields             |
| `codex`       | 0.178.0 | 0.179.0 | Open                      | Private stdio app-server turns and native typed failures |
| `copilot`     | 1.0.70  | 1.0.129 | Open                      | RPC protocols 3 and 4                                    |
| `pi`          | 1.4.0   | 1.10.0  | Open                      | Earliest tested hosted release                           |
| `antigravity` | 1.5.20  | 1.6.1   | Open                      | Session settings and stream-json input in headless mode  |
| `hermes`      | 1.0.7   | 1.0.7   | 1.0.8                     | Private persistence, delegation and process cleanup APIs |
| `opencode`    | 2.4.0   | 2.6.4   | Open                      | Declared Copilot token and native plugin hooks           |

The target image pins the five core CLIs to the tested releases. For local contributed adapters,
use [OpenCode 2.6.4](https://github.com/anomalyco/opencode/releases/tag/v2.6.4) and
[Hermes 1.0.7](https://github.com/NousResearch/hermes-agent/tree/v1.0.7).

An open upper bound accepts newer releases at version preflight. An exclusive upper bound limits
admission to versions covered by the adapter. Version preflight requires a stable numeric `MAJOR.MINOR.PATCH` release and
rejects prerelease builds such as `-alpha` or `-beta`. Claude retains its first-turn check using
the same range declaration.
Contained Claude launches disable the native auto-updater to preserve the image's exact tested pin.

Codex is tested with the official CLI and bundled app-server at **0.179.0**. Install it with
`npm install -g @openai/codex@0.179.0` and verify `codex --version`.
Codex uses one private `codex app-server --listen stdio://` process per turn attempt. It
initializes the protocol, starts or resumes the exact native thread, and correlates turn events
by thread and turn ID. Native configuration, credentials and hooks retain their existing owner. API keys use the private
login RPC with ephemeral native storage; saved user logins are preserved.

For a new thread, Zeroshot requests a title such as `Zeroshot · 8f21a4bc · Worker · 2.1`.
Here `2.1` means instance 2, execution 1. The run tag uses the last eight hexadecimal digits
of the public run UUID, or a short digest for other IDs. The public node name is capitalized
and hyphens and underscores become spaces. Empty labels, identifiers longer than 32 characters
and labels containing known private values appear as `Node`.

Active Memory helpers use role names such as `Zeroshot · 8f21a4bc · Graph memory`.
Parallel repository maintenance batches keep one execution ID to distinguish them.
Codex can ignore or reject the request without delaying the turn. Resuming a thread
leaves its title alone.

Remote control is disabled for every owned child, including configuration inspection, without
changing saved preferences. `--remote-control` is reserved by Zeroshot.
Codex app-server cannot selectively skip user configuration or user/project rules. Zeroshot rejects
`--ignore-user-config` and `--ignore-rules` in `harnessConfig.args` before launching a child;
remove the named option from the reported node's configuration. Neither option is dropped or emulated.
The adapter constrains output with `turn/start.outputSchema`; there is no exec fallback. On
cancellation it requests `turn/interrupt`, then confirms contained descendant cleanup with the
existing bounded kill fallback. Protocol records are bounded to 64 MiB and request exchanges
have a 30-second deadline. Native cumulative token updates replace provisional observations;
settlement records one reconciled delta. Durable live totals and status/watch visibility are
tracked separately in #1404. See the [official app-server protocol](https://developers.openai.com/codex/app-server).

Copilot must report the integer `3` or `4` in `protocolVersion` when it connects. CLI version
preflight alone cannot establish RPC compatibility. Copilot 1.0.103 uses protocol 3 and accepts
top-level provider settings. Copilot 1.0.129 uses protocol 4. On that protocol, Zeroshot sends
custom connections and model settings in `inference.providers` and `inference.models` when
creating or resuming a session. Keep the original provider model ID in the runtime plan.

Install `npm install -g @github/copilot@1.0.129` and check `copilot --no-auto-update --version`
using the same executable selected for Zeroshot.

The Copilot launcher can select a newer, previously downloaded runtime from its cache, even after
installing an older npm package. Zeroshot passes `--no-auto-update` and sets
`COPILOT_AUTO_UPDATE=false` to retain the installed runtime without deleting shared user caches.

Local builds enable `contributed-harnesses` by default. Platform and the default target image disable
default features and independently admit only the core registry. Targets advertise enabled pairs
through `openengine.runtime-harnesses/v1`; installing a CLI doesn't enable its adapter. Contributed
lanes require positive advertisement, while older targets without the extension retain legacy core
submissions.

Core adapters receive product maintenance. Contributors maintain their adapters; zeroshot doesn't
guarantee contributed-harness compatibility with native releases. Both groups must implement the same
full execution, session and Active Memory contracts. Each runtime names its harness, provider and
model explicitly. Model identifiers remain provider-owned strings.

Gateway connections carry `GATEWAY_BASE_URL` and `GATEWAY_API_KEY`. Pi, Copilot, OpenCode and Hermes
also require `GATEWAY_API`: `openai-responses`, `openai-completions` or `anthropic-messages`.
Codex always uses Responses; Claude always uses Messages. Copilot's Bedrock lane uses AWS's
OpenAI-compatible Responses endpoint with `AWS_BEARER_TOKEN_BEDROCK` and `AWS_REGION`; an optional
`AWS_BEDROCK_BASE_URL` preserves a custom endpoint. Models must support the chosen native API.
Codex and Claude `foundry` lanes share one Microsoft Foundry connection; see
[Microsoft Foundry](../concepts/runtimes-and-connections.md#microsoft-foundry).

Local native login works for Codex/OpenAI, Claude/Anthropic, Copilot/GitHub and its OpenAI,
Anthropic and OpenRouter BYOK lanes, Pi/Anthropic, OpenAI, GitHub and Google, and Antigravity/Google. OpenCode and
Hermes retain native authentication for every supported provider except gateway, including the native AWS
credential chain for Bedrock. OpenCode's `opencode` (Zen) and `opencode-go` (Go) lanes reuse the
native OpenCode account login; a declared `OPENCODE_API_KEY` serves both. Other lanes require
declared connections. GitHub connections use
`COPILOT_GITHUB_TOKEN`; each harness owns its native exchange and refresh behavior. OpenCode sends
a declared GitHub token unchanged as a bearer token; without one, OpenCode's `github` lane uses the
native GitHub Copilot login. Declared credentials use private runtime state and preserve saved
logins.

Local OpenCode and Hermes runs preserve native configuration discovery with declared credentials.
Their declared authentication takes precedence over ambient authentication for the selected lane,
while native settings and plugins continue to apply. OpenCode keeps `HOME`, its configuration
directory and its native permission policy, while its data, state and cache (database, saved
logins, sessions, logs) live in a private directory per node session that is removed when the
session closes.

File-defined OpenCode model mappings, display names and non-authentication headers still apply.
Without a declared credential, the adapter copies the integration's active saved login, if present.
Go follows the native provider's account selection, including a legacy standalone Go key.
Keys and logins without an expiry are copied once per node session. OpenCode renews expiring
OAuth logins in the user's profile as needed. The private copy receives only the access token
and account metadata. Later turns recheck for renewal, account switches and logout. A turn that
outlasts its access token can fail authentication.

The managed-session plugin removes `opencode_session_move` from the tool registry, so a session
keeps its assigned working directory. Renaming stays available. The plugin fails the turn if a
model request conflicts with its declared authentication or endpoint. Each session starts with a
private model ID and the plugin selects the authored model before the prompt runs. A new
session uses the node name as its title unless a native
`--title` was supplied. Resumed sessions keep their title. Managed sessions skip automatic title
generation. If the managed-session plugin fails to load, OpenCode cannot select the authored
model. Native plugins and custom transports run with the CLI's authority. Local OpenCode skips
configuration inspection because it can start background dependency work, and leaves `--auto` unset.

Hermes uses the interpreter from its installed canonical executable and native configuration
factories without attaching to its shared gateway. Local profiles, plugins, MCP and permissions
remain native. Declared connections override native dotenv values. Remote backends retain native
containment limits. Missing native acknowledgement makes cleanup unconfirmed and fails execution;
unreported child usage makes totals incomplete.

Hermes 1.0.7 provides GitHub authentication through its `github-copilot` plugin. For
`hermes/github`, run `hermes plugins install github-copilot` and enable the plugin in-process
in the selected Hermes profile. Other connections do not require it. When restoring an older
checkpoint, Zeroshot uses SQLite to commit the private write-ahead log to `hermes.sqlite`
before renaming that database to `state.db`. Conflicting databases or leftover legacy
sidecars stop the restore. The user's profile database stays separate.

Antigravity's `google` lane runs `agy` as its user set it up when no connection is declared: the
saved Google sign-in, or the user's own Gemini API key setting. A declared `GEMINI_API_KEY` selects
the Gemini API for that run through a session-only setting, so the user's settings file and sign-in
stay as they are. Contained targets always need the key. Antigravity accepts the model names of
its own catalog and of `customModelsConfig`, which a node can pass as inline `--settings`.
Local runs keep the user's native settings, rules, skills and MCP servers. zeroshot grants every
tool permission only when the node has no native arguments and the user's `settings.json` sets
no `toolPermission`, `agentMode` or ask rule; Antigravity's deny rules and terminal sandbox apply
either way. Without the grant nobody can approve a tool call in a run, and a turn that ends
at a denied call fails the node: add `--dangerously-skip-permissions` to the node's native
arguments or allow the calls in Antigravity's settings. The adapter reads tool calls from the
event stream. Antigravity loads hooks only from its home and project configuration, and a run
never writes into the user's home or workspace, so the adapter installs a hook only on a target,
where each node session has its own home. That hook hands each model call the memory lessons
selected since the previous one and the steers due by then: the lessons as system messages, each
steer as user messages, split where Antigravity would cut a longer message. Antigravity silently
cuts any user message after about 192 KB, so a node whose prompt is longer fails before Antigravity
starts; shorten its instructions or input. On a local run, and for anything no model call took,
each steer and the turn's lessons, joined into one message, go to Antigravity's stream-json stdin.
Antigravity takes such a message only after the turn in progress ends: it starts a further turn in
the same process, and that turn's result is the node's answer. A native subagent reports neither
its tool calls nor its token usage, so the totals of a turn that used one are
incomplete. Every launch turns off Antigravity's self-update, so no turn replaces the release its
run checked.

## Managed MCP tests

Run `npm run test:mcp -- IMAGE` with the local target image containing the tested versions above.
The test renders settings through the Rust adapters, starts all five real CLIs in a network-disabled
container and uses a loopback proxy, two Streamable HTTP servers and scripted model responses.
It checks the effective tool catalog, an allowed call on each server, a forced call to an excluded
tool, and a narrower selection on resume after the server adds a tool. Each CLI runs with
host-provided bindings and again with a synthetic [local profile](../reference/runtime-plan.md#local-mcp-logins).
The local cases also check that omitted user servers receive no discovery requests and the
original server definitions survive resume.

| Harness     | Hosted configuration                                                                                                                                                    |
| ----------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Codex       | A private `config.toml` sets `required`, `enabled_tools` and a bearer environment reference. Approval is configured per managed server.                                 |
| Claude Code | A strict MCP file and a main agent with an explicit tool list preserve structured output and ToolSearch. Permission flags alone do not filter discovery.                |
| Copilot     | RPC v4 sends `mcpServers` on create and resume. Approve once only when the prompt and dispatch identities agree, the node selected the pair and host policy permits it. |
| Pi          | Enable `builtin:mcp` explicitly. Combine hidden exposure and direct tool overrides with the qualified names in `--tools`.                                               |
| Antigravity | A private `mcp_config.json` sets `enabledTools` for eager and deferred calls. The tested version omits dotted names, so those selections are rejected.                  |

For local selections, Codex uses process overrides. Claude Code receives a strict file containing
only the selected definitions. Copilot merges user configuration into RPC sessions, so omitted
entries get disabled placeholders without credentials. Pi disables automatic MCP loading and
registers the selected definitions through its native extension. The fixture checks refresh of a
synthetic expired grant and preserves the user's built-in tool permissions. Antigravity reads a
private configuration with migration disabled and links the original account directory. Local
selection keeps native server names so the CLI can locate an existing login.

The fixture also returns HTTP 401 and 503 during initialization. Codex stops before sending
a model request. The other four clients can continue without the unavailable tools. Hosts need
authenticated discovery at admission and a way to report proxy failures after admission.
A successful harness exit does not prove the server connected.

Before enabling support in a deployment, retest discovery, calls and resume with live models,
the production proxy and its CA. Test an expired grant and a failed server startup. Retain
sanitized evidence for each pinned version. The offline fixture cannot establish those results.
Prior turns can mention a removed tool after resume even when dispatch rejects new calls.

## Execution environment

Every per-node harness child process receives these public, nonsecret execution labels, including
agent verifiers and host-owned auxiliary agents. Local and contained launches use the same contract.

| Variable                    | Value                                                                                                                            |
| --------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| `ZEROSHOT_RUN_ID`           | Owning run's existing ID.                                                                                                        |
| `ZEROSHOT_NODE_NAME`        | Authored node name, or the auxiliary agent's host-owned name.                                                                    |
| `ZEROSHOT_NODE_KIND`        | Graph kind: `step` or `verifier`.                                                                                                |
| `ZEROSHOT_NODE_INSTANCE_ID` | Existing run-scoped node instance; mapped items have distinct identities, while retries and loop revisits retain their instance. |
| `ZEROSHOT_EXECUTION_REF`    | Opaque public execution selector shared with logs, attach and diagnostics.                                                       |
| `ZEROSHOT_NODE_ATTEMPT`     | One-based reducer attempt within the current node visit.                                                                         |
| `ZEROSHOT_NODE_ITERATION`   | One-based iteration of the innermost enclosing authored loop; `0` outside loops.                                                 |

For outer iteration 3 and inner iteration 2, a node inside the inner loop sees iteration `2`.
A node in the outer body after the inner loop sees `3`. The inner count restarts at `1` on the
next outer visit; a node after all loops sees `0`. Map indices do not affect iteration values.

Reducer retries keep the iteration and advance the attempt. Fresh loop visits follow the reducer's
attempt reset. Harness continuations, provider retries, structured-output corrections and configuration
inspection launches retain the dispatch metadata; spawning a process never advances either number.
Auxiliary agents use their own run, node and execution identities, iteration `0` outside authored
loops, and attempt `1` unless the host request explicitly represents a retry of that visit.

zeroshot applies these labels after environment merges, replacing stale incoming values, with
case-insensitive names on Windows. It never changes the controller's process environment or puts
labels in credential connections. Descendant tools and hooks may inherit them subject to native
harness filtering; remote tool backends retain their own environment policies. Descendants can keep
or change inherited labels, so they are not secrets or evidence of authorization. Native control,
decision and delivery nodes do not acquire a fabricated harness process.

## Contribute an adapter

Add an implementation under `zeroshot/src/harnesses/adapters/contributed/` and register it in that
directory's `register` function. Core implementations live beside it under `adapters/core/`;
existing public `native_v2_codex`, `native_v2_claude`, `native_v2_copilot` and `native_v2_pi` module
paths remain available to embedders.

A registration supplies a descriptor, an optional `HarnessCliVersion` declaration (range, version
arguments/parser, native environment selector and upgrade step), provider-access declarations, local path normalization, pure
reserved-control validation for `harnessConfig`, and a factory. Keep descriptors pure: no credential reads, filesystem inspection, process launches or
provider requests. The registry validates bounded harness/provider IDs and compatible pairs.
Factories receive `HarnessBuildContext` and return `HarnessAdapter` with `NodeDriver` and
`SessionFactory` implementations.

Run closure drains active invocations before calling the optional `NodeDriver::close_run` hook.
Use it to release run-owned bookkeeping while preserving native sessions owned by an ACP session.
The hook may be called repeatedly.

Adapters own native protocols, authentication translation and permission handling, including their
environment allowlists and home/path expansion. Use shared process and session helpers for private
execution files, bounded streaming, cancellation and cleanup. Apply the shared
`provider_process::apply_execution_environment` helper after environment merges for every agent launch. Support workers and verifiers with
authoritative response validation, bounded corrections, reusable sessions, live output and usage
that reports uncertainty when totals are incomplete.

Install the native Active Memory hook, plugin or bridge in the adapter. Shared memory owns recall
budgets, receipts and maintenance; missing acknowledgement means unknown delivery evidence. Declare
how the harness takes a steer at a tool call (`SteerRoute`). For a native message channel, confirm
delivery with `ActiveMemoryHooks::steer_shown` when the harness reports the message in the conversation.
OpenCode's plugin acknowledges after it stores the message (`Extension { stored: true }`).
A harness whose hook runs before each model call is handed what the tool calls selected and the
steers due by then (`NextCall`); that hand-over shows the steers. Harnesses without a message channel carry the
steer in hook context. Place neither a
steer nor a lesson inside a tool result, and say whether the harness keeps tool-call context in its
session (`HookQuery::context_kept`).

Run focused fixtures and shared registry/session tests. The ignored contract in
`harnesses/live_tests.rs` requires a disposable test repository and explicit `ZEROSHOT_LIVE_HARNESS`,
`ZEROSHOT_LIVE_PROVIDER`, `ZEROSHOT_LIVE_MODEL` and `ZEROSHOT_LIVE_WORKSPACE` values. Set
`ZEROSHOT_LIVE_CLI_BINARY` to a separately built CLI's absolute path for memory callbacks. Optional
`ZEROSHOT_LIVE_CONNECTION_FIELDS` lists additional declared field names, separated by commas.
For the Hermes bridge tests, set `HERMES_SOURCE` to the Hermes source directory and
`HERMES_COPILOT_PLUGIN` to the installed plugin directory. With the Hermes Python environment
active, run the native suite and check the core-only library from the repository root.

```bash
python -m unittest discover -s zeroshot/src/harnesses/adapters/contributed/hermes/tests -p 'native_*_test.py'
cargo check --locked --package zeroshot --lib --no-default-features
```

## Provider recovery

Keep native error parsing, credential eligibility, account checks and session continuation in
the adapter. Pass a single semantic `RetryHint` to the runner only after a failed turn. Use
`Unclassified` only when one safe continuation is supported. Leave the hint absent for ordinary
process failures. Report native retries and tool lifecycles through `DriverControl`. The runner
owns elapsed time, jitter, cancellation and wait reporting. A reset requires evidence from the
active account, a blocking limit and an exact timestamp. Exercise ambiguous evidence, success
after warnings and unsafe replay with native protocol fixtures.

## Native configuration ownership

All registered adapters implement [per-node native configuration](../reference/runtime-plan.md#per-node-native-harness-configuration).
Keep carrier parsing shared and reserved controls adapter-local. Bind configuration at the invocation
or session boundary, never on the lane-wide adapter. Native APIs use object options; CLI arguments
remain argument tokens. Preserve the same configuration on corrections, retries and session resumes.
Leave unknown native names and values to native initialization. Do not add an option allowlist, portable
permission policy, native validation prompt, or generalized inspection subprocess.

Owned authentication, transport, response schemas, identity, memory hooks and containment cannot be
replaced through overrides. Existing permission inspection only decides whether to add an automatic
local bypass. Native initialization failure must preserve its bounded redacted cause and node/harness
identity, settle cleanup, and skip automatic correction/fallback/retry. Focused process/session tests
must cover forwarding, isolation, reuse and rejection for every registered adapter.

## Conversations in checkpoints

Adapters select the files belonging to a conversation identifier and name their destination under
the successor's provider session storage. Before carrying an unvisited conversation into another
checkpoint, the runner calls the admitted adapter's `SessionFactory::validate_conversation`.
The default accepts a custom factory's existing format. Adapters never
split, redact or pack transcripts, and change one only where the provider records its working
directory inside it.
Capture includes the identifier and Codex's cumulative usage baseline as one complete unit, bounded
at 1 GiB. Shared checkpoint code copies raw files beside `workspace` into the lineage's deduplicating
repository and rejects absolute, escaping or symlink names. Checkpoint deletion removes this data.
Credentials and configuration are excluded. Missing or unsupported material starts a new conversation
with a node-naming system log; a failed continued turn follows the existing attempt policy and its
retry starts new. Capture never fails a checkpoint.
Codex requires a cumulative usage report covering the latest turn; absent usage, including an older
baseline retained for in-run accounting, makes that checkpoint's conversation unavailable. Contained
restores assign provider ownership to restored files and their ancestors through the private session
home, so nested storage stays accessible without changing any directory outside that home.

Codex captures its named rollout under `sessions`; Claude captures the named transcript and its
session directory under the cwd-specific project, relocating them for the successor workspace. Pi
captures the named session JSONL. Pi finds a session ID only among the sessions of its working
directory, which the file's first line names, so restore writes that line again with the successor
workspace and copies every later line unchanged; a first line that is no such header starts a new
conversation. Copilot captures the named `session-state` directory. Antigravity
captures the conversation's database and artifact directory, which it resumes by ID from any
working directory. Hermes captures the private node's SQLite database and sidecars. When the run
enables workspace checkpoints
and the host attaches a checkpoint store, OpenCode exports the session's settled messages to a
private file after each completed node-instance turn. The credential database stays in private
session storage. On restore, OpenCode imports the export into the successor's private store for its workspace
and confirms the session ID before steering receipts carry over. A missing export, a legacy
database snapshot or a failed import starts a fresh conversation and logs the reason when the
node runs. Local and contained OpenCode use the same transfer.

Hosts implementing workspace storage receive `ConversationFiles` through the optional
`RunCheckpointStore::retain_conversations` method. Store the files outside the exported workspace
and return the selected files through `restored_conversations`, including continuations with a
retained workspace. Existing hosts compile without these methods and use the logged fallback.

The ignored `checkpoint_conversation_live_contract` in `harnesses/live_tests.rs` verifies recall
after capture and restoration with a new workspace and empty provider storage. It uses the same
`ZEROSHOT_LIVE_*` settings as the shared live contract. The local CLI's ignored
`live_suspended_conversation` checks recall through the built binary. Before release, run the adapter
contract with each supported CLI/provider lane; the owner also checks suspended hosted runs after
installing conversation storage support on that host.

Authored node `instructions` accept up to 262,144 UTF-8 bytes. Steering uses the same bound. The
native tool-call carrier on every agent conversation, whether Active Memory is on or off, picks a
steer up at a tool call. From there it travels as a user message through Claude Code's
stream-json stdin, Antigravity's hook before its next model call (its stream-json stdin on a local
run), Copilot's `session.send` in `immediate` mode, Pi's steering queue or a stored OpenCode
session message, and inside hook context on Codex and Hermes. The host supplies the shared carrier
frame bound to each adapter; adapters retain installation and acknowledgement ownership.
