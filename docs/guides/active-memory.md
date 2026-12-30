---
description: 'Reuse lessons from earlier runs. Configure Active Memory, preserve its storage and initialize it from local run history.'
---

# Active Memory

Active Memory carries useful lessons from one run to the next. It saves guidance about costly
mistakes and recurring work, then supplies relevant lessons when an agent encounters related code
or runs the same graph again. It is enabled by default.

After the main graph finishes, a postmortem reviews the evidence, updates existing lessons and
proposes new ones. Workers do not write directly to memory. Routine summaries and generic advice
do not qualify as lessons.

## Configuration

Add these optional fields to your runtime JSON alongside `harness`, `provider`, `size` and `nodes`:

```json
{
  "activeMemory": {
    "repository": true,
    "graph": true,
    "nodeInjectionTokens": 16000,
    "hookInjectionTokens": 8000
  },
  "globalAgents": {
    "postmortem": {
      "enabled": true,
      "sourceNode": "worker",
      "timeoutMs": 600000
    }
  }
}
```

- Set `repository` or `graph` to `false` to stop reading and collecting lessons for that scope.
  Set both to `false` to disable Active Memory.
- Set `postmortem.enabled` to `false` to keep reading saved lessons without updating them.
- `nodeInjectionTokens` limits graph guidance per node invocation; `hookInjectionTokens` limits
  repository recall per tool callback. They default to 16000 and 8000 approximate tokens and each
  accepts 1–64000. One approximate token permits four UTF-8 bytes, including formatting. There is
  no cumulative conversation or run budget.
- `sourceNode` selects the agent whose model, provider and connections the postmortem uses.
  With neither `sourceNode` nor `runtime`, Zeroshot selects the first agent worker in graph order,
  then the first agent verifier. If neither exists, it skips the postmortem without a warning.
- `timeoutMs` defaults to ten minutes and accepts 1–600000 milliseconds. Startup, investigation and
  all batches and retries share that deadline. Completed specialist work can publish after another
  specialist times out; an incomplete maintenance specialist publishes none of its decisions.

`budgetBytes` is replaced by the two injection limits; remove it from saved runtime JSON when upgrading.

### Use an independent model

For a script-only graph, or to review a run with a different model, set
`globalAgents.postmortem.runtime` and omit `sourceNode`. For example, use this fragment in
the runtime file to send all postmortem specialists to Codex.

```json
{
  "globalAgents": {
    "postmortem": {
      "runtime": {
        "kind": "agent",
        "lane": { "harness": "codex", "provider": "openai" },
        "model": "gpt-6.1-sol",
        "effort": "medium"
      }
    }
  }
}
```

Omit `lane` to use the run's default harness and provider. Standard agent model limits,
`harnessConfig` and `connections` apply. Each specialist starts a separate session. Leave
`sessionScope` unset or choose `execution`. A named target must advertise
[`openengine.postmortem-runtime/v1`](../reference/target-runtime.md#discovery-and-sizes).

The run checks the agent's connection requirements before starting. Missing credentials
fail admission without falling back to another model. Disabling the postmortem or both memory
scopes keeps these settings dormant. Script evidence includes observed completion positions,
execution metadata and redacted logs. Raw script records are excluded. An agent that receives a
script result can still include it in its own evidence.

These settings apply per run, so saved profiles can use different policies. Postmortem model usage
counts toward the run total. An ordinary postmortem failure appears in the logs and does not change
the main graph's result.

Initialization failures name the lessons file when applicable and retain the safe underlying
cause in error logs, including when postmortem is disabled but recall is enabled. Failed
specialists log their role and cause, followed by one error summary. Confirmed hook configuration
or carrier failures are reported once per execution; a conversation without tool callbacks is
not treated as a failure. These auxiliary errors do not become primary graph failure evidence.
Foreground `run` and `watch` print the latest five memory error records on stderr when the run
finishes or fails. `resume` also checks that stream after its receipt, within the existing five-second log-read
deadline; longer-running continuations can be followed with `watch RUN_ID`. Complete diagnostics remain in
`zeroshot logs RUN_ID`. Disabling both memory scopes skips store initialization without a warning.

While the postmortem runs, the run stays `running`. `status` and `list` carry the recorded graph
outcome in `status.graphResult`; `watch` and foreground `run` print it immediately. A log line
records that outcome and says the postmortem is running. The run finishes after postmortem,
usage accounting and cleanup, and then only `terminalResult` remains. The foreground command
waits until then and exits according to that final result.

A force stop during the postmortem cancels and drains it while preserving the recorded graph
result. Ordinary postmortem errors and controller restart after confirmed cleanup also preserve
that result. A runtime or cleanup failure during finalization can prevent completion or produce
a final `runtime_failed` or `runtime_lost` result, so `graphResult` is not a guarantee of the final
run outcome. See [observing run results](observe-and-control.md#inventory-and-current-status).

## Indexing and retrieval

Repository lessons match file paths, folders, identifiers and keyword groups. Graph lessons belong
to a particular compiled graph and node; changing the graph creates a new scope. Lessons do not
transfer automatically across graph versions.

Each run reads a snapshot of memory. New lessons become available to future runs. Matching makes
no model calls. An ID/revision is supplied once per provider conversation; compaction does not reset
this deduplication. Copilot does not keep tool-call context in its session, so there a repository
lesson is supplied once per execution. Each matching injection gets its own context limit.

Repository lessons arrive through the harness at matching tool calls. Disabled hooks can prevent
delivery, and scripts that hide their file paths can miss matches. See the
[matching and delivery rules](../reference/active-memory.md#indexing-and-retrieval) for details.

## Storage and backups { #persistence-and-run-completion }

Local runs share a database outside your checkouts, with separate repository scopes:

| Platform      | Default database                                              |
| ------------- | ------------------------------------------------------------- |
| Linux / macOS | `~/.local/state/zeroshot/active-memory/lessons.sqlite3`       |
| Windows       | `%LOCALAPPDATA%\zeroshot\state\active-memory\lessons.sqlite3` |

On Unix, `XDG_STATE_HOME` changes the base directory. `ZEROSHOT_STATE_DIR` takes precedence on all
platforms and selects `STATE_DIR/active-memory/lessons.sqlite3`. Changing either variable selects a
store; it does not move existing lessons.

A direct Docker target uses `<target-storage>/active-memory/lessons.sqlite3`, shared by its
submitters with repository scopes. Preserve its storage volume when recreating the container.
Local and target stores do not synchronize automatically. ACP integration is not supported.

Executable updates and normal run cleanup preserve memory. There are no automatic backups or
built-in undo for changed or retired lessons. To back up or move it, stop all zeroshot processes
using the store and copy the whole `active-memory/` directory, including SQLite journal files.
Restore it while those processes are stopped.

## Export lessons during a run

`memory list` prints one JSON document containing active lessons, including lessons for unrelated
graphs. It works while runs publish new lessons and needs no run history or model connection.

```bash
zeroshot memory list --json > lessons.json
zeroshot memory list --repository owner/repo
zeroshot memory list --target docker --repository owner/repo --scope repository
zeroshot memory list --target platform --repository-id repo:YOUR_ID --scope graph
zeroshot memory list --graph-hash aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
```

JSON is the default; `--json` is explicit and optional. Omitting filters exports the whole authorized
store, including graphs without a repository. `--repository` accepts a GitHub `owner/name` using the
admitted spelling. It checks both native GitHub identity namespaces. If both are retained, even when
one has only deleted lessons, the command fails and lists safe candidate IDs for `--repository-id`.
An exact repository filter includes repository-qualified graph lessons and excludes unqualified
graphs. Names are never matched by display labels, paths or other forges.

`--scope repository|graph` defaults to both. `--graph-hash` accepts a 64-character lowercase SHA-256,
implies graph scope and conflicts with `--scope repository`. All filters intersect. No matches,
a missing local database or an absent authorized organization namespace returns
`{"format_version":1,"lessons":[]}`. Unsupported target access, missing hosted schema/backend,
unreadable storage and corrupt or oversized snapshots are errors, with a nonzero exit status.

The result is a complete snapshot sorted by lesson ID, bounded to 10,000 active lessons and 64 MiB
of UTF-8 JSON. It contains no evidence, deletion history or matching details. `repository_id` is the
stored identity; `repository` is a verified owner/name when known, otherwise null. An export by name
uses that name; local queries without trusted alias metadata return null. Older lessons can lack
repository associations or creation/update times. Times, when known, are UTC Unix milliseconds.
Edits advance each lesson's revision even within one millisecond. This is a snapshot, not a sync
cursor or a restorable SQLite backup.

Local listing opens an existing database read-only, validates schema and records in one WAL-aware
transaction, and never initializes, migrates or repairs storage. SQLite may coordinate through
transient WAL sidecars. If it cannot safely read the snapshot, export fails. A later normal writable
open atomically upgrades old stores; historical timestamps remain null, and future writes record
times. Older writers must be upgraded before writing the new schema.

Named targets must advertise `openengine.memory-export/v1`; there is no local fallback. Standalone
Direct targets expose their configured shared store under their fixed target identity. Private task
listeners and generic hosted listeners refuse this route. Platform supplies its own authorized
organization endpoint, with existing authentication and delegation permissions. The CLI refuses
partial responses and cross-origin redirects. See the [shared HTTP contract](../reference/active-memory.md#memory-export-v1).

## Initialize from local history

Ask your agent to use the `zeroshot-memory-init` skill to learn from completed local runs.
`zeroshot update` installs managed skills by default. See
[skill installation](../reference/installation.md#managed-skills) for the opt-out.

The skill inventories local runs and publishes the reviewed lessons together. Repository runs
require their recorded checkouts to stay stable through final review and publication. Workspace runs can
contribute graph lessons even after a managed folder is deleted.
Docker and Platform history are outside this workflow.

The skill uses this resumable command:

```console
zeroshot memory init --directory /path/to/session
zeroshot memory init --directory /path/to/session --ignore-repos owner/repo,other-repo --ignore-graphs autoresearch,GRAPH_HASH
```

Choose a session directory outside checkouts. Ignore values must match inventory aliases exactly;
saved exclusions apply when resuming. The inventory lists excluded runs and their reasons.
`phase: complete` returns the publication receipt; repeating a completed session does
not publish twice.

See [history initialization](../reference/active-memory.md#history-initialization) for alias matching,
repository identity checks and interruption recovery.

## Concurrent maintenance and hosting

Concurrent runs check lesson revisions before publishing, so stale updates cannot overwrite newer
advice. Hosting integrations must explicitly provide a memory namespace and enforce its access.
See [memory lifecycle and storage](../reference/active-memory.md) for maintenance, evidence and host
contracts.

[Steering](observe-and-control.md#steer-a-run) remains available with Active Memory off. Steers
have their own limits and arrive ahead of memory cards when they share a delivery channel.
