---
description: 'Observe durable run state in the browser or CLI, inspect node transcripts, reconnect to a run and stop work without changing its history.'
---

# Observe and control runs

Run state persists when an observation client leaves, and reconnecting does not change the run
lifetime.

## Browser

Run [`zeroshot ui`](../getting-started/install.md#open-the-workspace-ui), then select a run in **Runs**.
The read-only graph uses that run's admitted definition. Select a node for its inputs, outputs,
decisions, and transcript; use the timeline under the view to replay its history. Active runs update
live. Seeking pauses following; **Go live** returns to the latest event. Scrolling a transcript keeps
the graph live and follows new output only when you reach the bottom.

Switch the run view between **Steps** and **Graph**. Runs open in Steps until you choose the
graph, and a run you have not opened before starts in the view you chose last. Both show the same
replay position, and the selection carries over when you switch.

Resuming, answering a question, or retrying from a checkpoint extends the same row and URL.
Steps shows each attempt in order. Select an earlier attempt and choose **Show in graph** to
see the graph and runtime at that point. **Go to latest** returns to the current state.

In the graph, selecting a step opens it in the inspector, whose header names the groups that enclose
it, each a link up the hierarchy; while it is open, selecting the empty canvas or the header's first
link shows the run's own details. The graph
opens with only the groups that hold running, waiting or failed steps expanded.

**Steps** lists the work in the order it started. Each step shows its state, its decision and its
latest output line; steps that ran side by side stay together under the parallel group or map that
ran them, and each loop round starts with a heading, repeated where the run continued mid-round.
Selecting a step opens its input, transcript and result in place, with a link to show it in the
graph; opening steps never pauses the replay or following. The timeline's **Show node** opens that
node's latest step in the list. The list opens with the run's start, which holds its input and run
log, and a finished run closes with its result or failure.

Each step shows how long it took, from the ledger's recorded times; work carried over from an
earlier run shows none, because its recorded time is when it was imported. The status line adds the
run's duration, unknown when its first events predate recorded times, and the total tokens of the
work the run did itself, marked as a lower bound when an agent step reported no usage; an open step
lists its own token usage. A failed step shows in rust and a step that needed another attempt shows
its attempt count; decision values are shown as recorded and never judged.

For a direct target, open `/ui/` on its configured public origin. Closing either browser view
leaves the run active.

## Replay a repository on the map (beta)

Run `zeroshot world` from anywhere inside a Git checkout. The local player opens in your browser
and shows the latest frame. Press **Space** to replay from the beginning, drag the timeline to
scrub, or trim the range and choose **Export** to save a video. Stop the server with **Ctrl+C**.

```bash
zeroshot world
zeroshot world ../another-repo
zeroshot world --all
```

The first two commands show one repository. Replay uses the last fetched default branch
from `origin` when available, falling back to local `HEAD`. It excludes uncommitted edits.
On Windows, replay uses the folder layout. The optional dependency graph requires macOS or Linux.

`--all` discovers local repositories from the
workspace, configured World targets and recorded zeroshot runs. Add `--include-agents` to read
external coding agents' session archives on this machine. Check the visible repository and
session names before sharing a recording.

The player listens on loopback and prints its URL. Use `--no-open` to keep the browser closed
or `--port 0` to request a free port. The default is port 4180 with a fallback to a free port.
The map reads history locally. It cannot start or steer agents.

### Save a replay as an MP4

Run `zeroshot world render` inside a checkout to write `replay.mp4` in your current directory.
It uses headless Chrome or Chromium and prints the path when the file is ready. If the browser
is installed elsewhere, set `CHROME_BIN` or pass `--chrome PATH`. Use a browser with H.264 support.

```bash
zeroshot world render
zeroshot world render . ../client --title "Server and client" -o together.mp4
zeroshot world render --skin world --size 1080p --duration 30 --fps 30 -o landscape.mp4
```

The default is a 15-second square Blueprint video at 1080 × 1080 and 30 fps. The map fills
the frame, with repository labels and the month and year in the lower right. The camera makes
room as the map expands and holds its position while the buildings fit. Playback spreads time
across sampled Git trees, giving busier periods a little more time. The final map holds for
two seconds. Use `--title TEXT` to add a title in the upper left or `--watermark TEXT` to add
a credit in the lower left during the final hold. Choose a new output name each time.

A single-repo video shows version tags beside the date. World follows the first parent of the
replayed branch and recognizes tags such as `v1.2.3`, `1.2.3` and `v2.0.0-alpha.1`. The date
tracks the tagged commit. Package publication dates can differ. A brief highlight marks each
change. If versions change too quickly to read, only the last one appears during the final hold.
Missing tags and multi-repo videos leave the date on its own.

Only the selected local checkouts contribute. The export skips workspace discovery, factory
feeds, zeroshot runs and external agent sessions. Repository and folder names can appear
on the map. Review the video before sharing it. Use `zeroshot world ./render` to open the
player for a directory named `render`.

## Foreground and detached submission

`zeroshot run` follows the durable event stream by default and writes NDJSON. Add `--detach` to
return after submission:

```console
zeroshot run \
  --title "Update parser" \
  --template software-change --delivery none \
  --input input.json \
  --uniform-runtime-config runtime.json \
  --detach
```

Ctrl-C closes the terminal stream and leaves the controller running.

For local Windows launches inside a Job that forbids breakaway, explicitly pass
`--controller contained` to `run`. The default is `--controller detached`; it still requires
permission to leave every caller Job. Use the same selection on `resume` or `answer` when launching
a replacement controller. Named targets do not accept this local policy. Linux and macOS keep their
usual controller launch behavior.

Contained mode keeps the caller's native Job policy, the private controller bootstrap and hidden
console, and Zeroshot's own descendant Jobs and cleanup checks. Incompatible Job nesting is refused
before a worker executes. `--detach` only selects whether the CLI observes the run; closing or
killing that CLI alone does not establish controller loss or allow another writer.

Caller Job policy governs abrupt host closure. A non-breakaway Job, including `LimitFlags=0`,
does not necessarily terminate children when its last handle closes. Contained mode promises
neither termination with the caller nor survival of host closure. Use `zeroshot force-stop RUN_ID`
for explicit descendant cleanup. Resume retains the existing bounded ownership handoff and admits
only one continuation after the previous controller releases ownership.

## Inventory and current status

These commands are read-only and return JSON:

```console
zeroshot list
zeroshot status RUN_ID
```

A run ID belongs to the controller or target that created it. Pass `--target NAME` when reading one
from a named target. Finished status separates graph-authored `terminalResult.output` from optional
runtime-confirmed `metadata.deliveryReceipt`; graphs without delivery omit the receipt.

When the graph ends, `status` and `list` expose its recorded outcome as `status.graphResult`,
using the same shape as `terminalResult`, while `phase` remains `running` during the Active Memory
postmortem and finalization. For example:

```json
{
  "phase": "running",
  "activeExecutions": [],
  "graphResult": { "status": "failed", "reason": "worker_failed" }
}
```

`graphResult` is absent before the graph ends and after the run finishes, when `terminalResult`
is the only result. It remains visible if finalization enters `stopping`. `watch` emits the result
as soon as it is recorded, and foreground `run` prints that event and keeps waiting for finalization.
The log records the graph result once and says when the postmortem is running. Exit codes still
follow the final run result.

The recorded graph result does not guarantee the final run result. A force stop during the
postmortem cancels and drains that work and preserves the recorded graph result; ordinary
postmortem failures and controller restart after confirmed cleanup preserve it too. A runtime or
cleanup failure during finalization can instead prevent completion or end the run with
`runtime_failed` or `runtime_lost`. Read `terminalResult` once the run is finished.

Local inspection (`status`, `list`, `checkpoints`, `vectors`, `watch`, `logs` and `attach`) reads
retained history without taking recovery ownership or writing to the run directory. Finished and
suspended runs need no controller and retain their usual exit codes.

Each `status.activeExecutions` entry can include `startedAt`, the ledger recording time of that
execution's `NodeStarted`. Watch notifications also include optional `recordedAt` for the event
that produced the notification. Match the opaque `execution` selector across active sets to identify
starts and settlements, including retries and simultaneous map items. Status remains a summary;
completed execution timing is available through watch replay and the history API.

These times are Unix milliseconds recorded by the ledger, not precise provider start/stop
measurements. Events in one append transaction share a time, and `cursor` alone defines ordering
and reconnection boundaries. Missing times in older ledgers stay omitted. Imported history carries
its import time, not the time the original work ran. Log `timestamp` retains its producer meaning.

For an unfinished local run whose controller does not answer, `status` and each `list` entry keep
the recorded status and add an optional entry beside it:

```json
{ "controller": { "state": "lost", "observedAt": 1794470707000 } }
```

`lost` means the original controller process is confirmed absent and its original lease is released.
`unknown` means the evidence is insufficient, including an unreachable endpoint, a stalled process,
a reused PID, a replaced lease or a permission failure. `observedAt` is the time of this check in
Unix epoch milliseconds, not the time the controller died. The entry is omitted when the controller
answers and for finished or suspended runs. `checkpoints` also includes it when applicable. These three commands
exit 0 after a successful read, including when controller availability is lost or unknown.

For a fatal runtime error, a local controller tries to retain its original cause in a private, redacted note
of at most 4 KiB outside the ledger. Later `status` calls show that note on stderr, even if the
ledger cannot be read, and leave it unchanged. The ledger still determines the run's status;
the note cannot establish a terminal result or controller ownership. Storage failures can also
prevent this best-effort report. `list` returns readable runs and warns on stderr with the ID
and read error of each run it skips. Directories without a ledger are ignored.

Local controller requests wait at most 10 seconds for an answer. This includes the status checks
before `resume` and `checkpoints`, and the initial exchanges for `watch`, `logs` and `attach`.
`list` checks controllers with bounded concurrency under one shared deadline. Runs that could not
be checked within that budget retain their recorded status with an `unknown` controller. An established
stream may stay quiet indefinitely. Controller handoffs keep their separate retry budget.

For an unfinished run, `watch`, `logs` and `attach` print retained output, then exit 1 when the
local controller is unavailable. Their error names `zeroshot resume RUN_ID` and `zeroshot force-stop RUN_ID`. Inspection
does not record a terminal result: an unclaimed lost run keeps its recorded status on every read.
Only these explicit controls confirm loss under the controller lease before recording `runtime_lost`;
they refuse to take over a controller that still owns its lease or whose loss cannot be confirmed.
`steer` and `suspend` never take over: on a lost run they exit non-zero, name the two commands and
leave the recorded state unchanged.

## Token usage

`metadata.tokenUsage` contains run totals summed across agent invocations, including retries,
correction turns and auxiliary agents such as postmortem specialists. `inputTokens` means uncached
input only for every harness. Cache reads and cache writes appear only in their respective cache
counters, so the four token counters do not overlap and can be added.

| Field                      | Meaning                                               |
| -------------------------- | ----------------------------------------------------- |
| `inputTokens`              | Uncached input tokens, excluding cache reads/writes.  |
| `outputTokens`             | Output tokens reported by the harness.                |
| `cacheReadInputTokens`     | Input tokens reported as read from a prompt cache.    |
| `cacheCreationInputTokens` | Input tokens reported as written to a prompt cache.   |
| `complete`                 | Whether every invocation reported usable token usage. |

When `complete` is `false`, the totals retain known usage but at least one invocation's usage is
missing or unusable. An omitted cache counter means at least one invocation did not report that
counter; its run total is unknown, not zero. Cache counters can be omitted even when `complete` is
`true`. Script nodes record zero for all four counters and preserve known cache totals.
Previously recorded runs retain their original numbers.

## Failure evidence and mapped executions

Failed `terminalResult.context` separates the known runtime cause (`primary`) from recent recorded
execution errors (`recorded`) and verifier results (`verifiers`). Each verifier result is the latest
recorded result for that graph node and map path. Its bounded, credential-redacted `message` contains
the graph's actual `signals` and `diagnostic`; the runtime assigns no general meaning to their names
or labels. A later result replaces an earlier result in this summary, while logs retain both.
Recorded evidence can include recovered attempts or parallel work and does not prove that a result
caused the terminal failure. An independently known runtime cause remains in `primary`.

`exhaustedLoops` identifies completed exhausted loop visits with `node`, `completedIterations`, and
an optional `mapIndices` path. The count is the actual number of completed loop rounds, including
all work within each round; execution retries and verifier completion counts do not add rounds.
Completed exhausted loops in settled branches of an unreachable parallel join are retained.
Discarded race and map-item paths do not contribute loop entries or consume the summary bound.
A converged loop does not appear as exhausted. The summary keeps at most five entries in each
collection. `incomplete: true` means evidence was omitted or could not be retained. This warning
persists even if later loop visits converge and remove all retained loop entries. Full details may
still be available in logs. Failure context freezes with the main outcome, before auxiliary work.

Each diagnostic can carry an `execution` object with the node name and stable opaque execution
selector, and a `cursor` pointing to its retained log. Missing cursors cannot be used for log
navigation. Status/watch `activeExecutions` and execution-associated log notifications also expose
`mapIndices`: zero-based indices, outermost map first. For example, `[1]` is the second item and
`[1, 2]` is its third nested item. Outside maps the field is omitted (older data also reads as an
empty path). Indices supplement execution identity without changing its opaque selector.
Successful terminal results keep their existing representation.

## Resume event and log streams

Codex, Claude, Copilot, Pi and Antigravity record native tool calls and completions in both logs
and node transcripts by default, including tool identity, available call IDs, arguments, reported
status and result excerpts. Missing status remains unknown. Known credentials are redacted before each
entry is shortened. Each complete call entry and each completion entry is limited to 8 KiB,
including its header and any visible truncation marker; large payloads retain their head and tail.
Intermediate cumulative updates are omitted. These limits apply only to logs, so storage grows
with tool count; they do not limit provider inputs, agent-visible results or total run storage.

`watch` follows status events; `logs` follows safe provider and controller log records. Both accept
an opaque cursor and resume strictly after it:

```console
zeroshot watch RUN_ID --after STATUS_CURSOR
zeroshot logs RUN_ID --after LOG_CURSOR
```

Cursors are opaque, so store the last fully consumed value and pass it back unchanged.
`logs --execution EXECUTION_REF` restricts output to one execution selector from status.

`watch` exits 0 when the run succeeded or suspended. When the run finished failed, it prints the same failure
summary on stderr as a failed foreground `run` and exits 1, so a script can start a run with
`--detach` and wait for its result with `zeroshot watch RUN_ID`. `logs` exits 0 when its stream
ends, whatever the run's result. The [CLI reference](../zeroshot-cli.md) lists the exit status of
`run`, `watch` and `logs`.

The producer records each log timestamp as a positive JavaScript-safe Unix epoch millisecond, and
durable replay preserves it.

## JSON error codes

Set `ZEROSHOT_ERROR_FORMAT=json` to receive a `zeroshot.error/v1` object on stderr when a CLI
command fails. Successful stdout and NDJSON events keep their existing format. The object contains
`kind`, `code`, `message`, optional `path` and `node` context, and an object-valued `details`.
Use `code` to distinguish a failed run or a request that needs correction from a transport outage:

| Condition                                                        | Kind              | Code                 | Details                          |
| ---------------------------------------------------------------- | ----------------- | -------------------- | -------------------------------- |
| A followed run failed (`run` or `watch`)                         | `run_failed`      | `run.failed`         | `runId`                          |
| Unknown registered target name                                   | `invalid_request` | `request.invalid`    | `{}`                             |
| Local registry has no workspace-recovery authorization           | `invalid_request` | `request.invalid`    | `{}`                             |
| Workspace-recovery authorization does not match the original run | `invalid_request` | `request.invalid`    | `{}`                             |
| Local workspace-recovery authorization is malformed              | `invalid_request` | `request.invalid`    | `{}`                             |
| Refusal relayed from the run's controller or a target            | `target`          | `invalid_request`    | Target's details, else `{}`      |
| Target transport failed                                          | `target`          | `target.unavailable` | `target` and `origin` when known |

`run.failed` reports a terminal outcome; retrying observation does not restart that run. Inspect its
status and logs before selecting a recovery action. Correct the request or local registry state
for the listed `request.invalid` refusals. A relayed `invalid_request` refusal says what to correct;
do not retry it unchanged. Transport failures remain `target.unavailable`.

The Python SDK maps `request.invalid` to `InvalidRequestError` and transport failures to
`TargetError`; relayed `invalid_request` refusals also arrive as `TargetError`, carrying the
controller's message. A failed run ends `Run.watch()` normally; `Run.wait()` returns its
`RunResult`. Call `RunResult.raise_for_failure()` to opt into `RunFailedError`.

## Attach to an active execution

Status can expose an active execution reference. Attach to its interactive event stream with:

```console
zeroshot attach RUN_ID EXECUTION_REF
```

Closing the attachment stream does not cancel the execution.

## Download a retained workspace

Download the latest retained files without starting another run:

```console
zeroshot export-workspace RUN_ID --target platform --output workspace.tar
zeroshot export-workspace RUN_ID --target platform --from-checkpoint CHECKPOINT_ID --output checkpoint.tar
```

Use `zeroshot checkpoints RUN_ID --target platform` to find an entry checkpoint ID. Omit
`--from-checkpoint` to export the latest retained workspace. The target authorizes access and
checks whether the retained state is still available. Other named hosted targets work the same way,
using their existing device login or `ZEROSHOT_API_KEY` and organization selection.

The target must advertise [workspace export](../concepts/targets.md#workspace-export-protocol).
An older target without this capability returns a clear unsupported error. Local and direct-target
exports are unavailable.

`--output` is required and must name a UTF-8 path that does not exist, including directories and dangling
symlinks. The CLI streams the raw tar into a private temporary file beside that path and publishes it
atomically without overwriting a competing file. It waits for the entire HTTP transfer, including
its framing, even after a complete tar has arrived. Transfer failures and Ctrl-C remove temporary
output and fail the command. The archive is never extracted and its contents are never executed.

## Restart or resume a failed run

Failed local runs and direct targets retain their workspace. By default, the CLI selects the newest
entry checkpoint and shows its ID:

```console
zeroshot resume RUN_ID
# Restore the checkpoint files too:
zeroshot resume RUN_ID --discard-workspace-changes
```

The checkpoint restores its completed prerequisites. Its selected node can run again, even if that
node completed before the failure. For example, a three-round review loop that reaches a terminal
directly after round 3 can still have its last entry checkpoint before review 3. Resuming from that
entry repeats review 3 while retaining rounds 1 and 2. If there is no entry checkpoint, the CLI
explains that and shows the explicit restart command. Older checkpoint records can lack an exact
entry boundary or the original prepared files. A checkpoint without a proven boundary cannot be
selected; explicit restart requires the retained original graph and input. Restoring original files
also requires their saved prepared snapshot. An ambiguous historical rewind reports unavailable
chronology instead of treating discarded work as part of the surviving history.

To restart where the failed run began, use:

```console
zeroshot resume RUN_ID --restart
```

Pass `--runtime-config FILE` or `--uniform-runtime-config FILE` to replace the resumed run's runtime
settings, including models, effort, harness configuration, connections and harness/provider selection.
Omitting both keeps the saved runtime. Zeroshot validates the replacement against the unchanged graph
and execution environment before restoring files or starting agents; the graph, input, source,
delivery lineage and selected checkpoint's completed prerequisites stay the same. Credentials are
resolved freshly. Native conversation restoration continues an existing conversation when supported,
including after a model change, with the existing fresh-session fallback when restoration fails.

`--restart` begins at the original graph entry, including after an answer, resume or rewind.
It removes the superseded graph history and appends the new work under the same run ID.

Confirmed Claude account/session quota exhaustion fails promptly as `refusal`, with the affected
node, available reset information and manual-resume guidance in `status` and terminal failure
context. Resume after provider usage becomes available; Zeroshot does not wait or resume
automatically. A clock hint without a date or timezone stays as supplied. Codex's message-only
usage-limit errors retain their existing crash retries; see the
[native failure signals](../reference/cluster/graph.md#graph-contract).

Recovery keeps the current workspace by default, including edits made after failure. Direct
targets keep their exact retained remote workspace. Graph selection does not restore files.

To select a specific entry instead of the newest one, list the available input checkpoints:

```console
zeroshot checkpoints RUN_ID
zeroshot resume RUN_ID --from-checkpoint CHECKPOINT_ID --discard-workspace-changes
```

Add `--discard-workspace-changes` to restore checkpoint files, or combine it with `--restart`
to restore the original prepared files. Local restoration replaces tracked, staged, untracked and
ignored files and the index while keeping attached HEAD, branch tips and Git configuration.
In-place folders cannot restore snapshots.

For a named target, add `--target NAME`. Clients negotiate workspace preservation; an unsupported
keep request fails before mutation. A paused run or a due wait continues on any target, because
continuing restores nothing. Checkpoint listings cover surviving history under the stable
run ID, including earlier entries after a handoff. Pass `--after CHECKPOINT_ID` with `nextAfter` to
fetch another page; discarded checkpoint cursors fail.

A selected checkpoint restores completed prerequisite outputs from immediately before its node. The selected node runs again. Parallel and mapped groups have one checkpoint
for the whole outer group, including nested groups and all mapped batches; individual concurrent
writers do not have separate snapshots. Read-only boundaries can share the same workspace bytes.

Both modes return the original `runId`. The authority selects the execution internally.
Resume and restart keep the public run ID and URL. A rewind keeps the exact history through
its saved cursor, removes the superseded suffix and appends replay. Steps and Graph use this same
surviving history. Checkpoint and suspended continuations restore captured `node_instance` provider
conversations; root restart starts new conversations. Operational receipts and token accounting
remain cumulative across all work.

An open watch or log stream closes with `HISTORY_RESET` when a rewind changes its history.
Discard state built from that stream and reload using the original run ID without `--after`.
The CLI exits with the structured diagnostic `kind: "history_reset", code: "history.reset"`;
it does not reconnect with the old cursor. Python watch and log iterators raise
`HistoryResetError`; `Run.wait()` reads fresh status and continues waiting. Rust subscriptions
return `SubscriptionCloseReason::HistoryReset`. Hosted NDJSON uses
`{"type":"closed","reason":"HISTORY_RESET"}`. A newly opened stream can resume strictly after
a retained position; a discarded position is refused rather than moved onto replayed work.

Local waits stay in place by default. To release local controllers during long waits, set
`ZEROSHOT_WAIT_IN_PLACE_THRESHOLD` to a whole number of seconds from `1` through `2592000`
(30 days) when submitting or resuming:

```console
ZEROSHOT_WAIT_IN_PLACE_THRESHOLD=3600 zeroshot run --profile my-profile --title "Long wait"
ZEROSHOT_WAIT_IN_PLACE_THRESHOLD=3600 zeroshot resume RUN_ID
```

Unset or empty keeps the default. Invalid values fail before a controller starts. This is a local
host setting; named targets use their own host policy. Waits shorter than the threshold remain
resident; eligible waits at or above it suspend once all active branches are quiescent. A short
timer in a parallel or mapped group keeps that group resident until the timer settles.

Suspension retains the original absolute `wait.dueAt` and completed work, then releases the
controller and workspace lease after publication and cleanup. Local runs can retain continuation
in their ledger even with workspace checkpoints disabled; this does not enable file restoration
or change checkpoint requirements on hosted targets. `zeroshot resume RUN_ID` refuses before the
deadline and continues after the wait once due, keeping current workspace files. Explicit restart
and checkpoint selections still rewind graph execution. Set the threshold again on resume to
apply it to later waits in the run. This setting does not schedule resumption.

To continue all due suspended waits in one pass, use:

```console
zeroshot resume --due
zeroshot resume --due --target my-direct-target
```

The command selects runs suspended for a wait whose recorded absolute `wait.dueAt`
is at or before the scan time. Future waits, request and command suspensions, running runs,
lost controllers and finished runs are left alone. It continues after each elapsed wait, keeping
completed work and current files. It does not rewind or restore files; rewind, discard, runtime
replacement and single-run selection options cannot be combined with `--due`. Hosted targets
are unsupported.

Each attempted run prints a JSON line with `action: resumed` and its resume `result`, or
`action: failed` and an `error`. Every action identifies the public `runId`; successful results contain that same identity. A final JSON line reports
`attempted`, `resumed` and `failed` counts. An empty batch exits 0. Individual refusals, including
missing credentials or workspaces, do not stop other attempts; any refusal makes the batch exit 1.
A listing or target connection failure also exits 1. Success acknowledges continuation rather than
waiting for the graph to finish. Repeated or overlapping invocations, including manual resumes,
select and guard the current execution inside the authority; stale operations refuse safely.
A failed action can also mean that a response was lost after admission; inspect status before a
manual retry. Later batch invocations retain the existing interrupted-launch reconciliation.

For cron, use an absolute executable path and the same state/configuration directories as your
interactive CLI. For example, run every minute (replace the paths with your own):

```cron
* * * * * ZEROSHOT_STATE_DIR=/home/alice/.local/state/zeroshot ZEROSHOT_CONFIG_DIR=/home/alice/.config/zeroshot /usr/local/bin/zeroshot resume --due >> /home/alice/zeroshot-resume.log 2>&1
```

On macOS, a launchd job can use `ProgramArguments` containing the absolute executable path,
`resume` and `--due`, with `StartInterval` set to `60`. Set the same state/configuration variables
through `EnvironmentVariables`, and set `StandardOutPath` and `StandardErrorPath` to retain actions
and refusals. Add `--target NAME` for a registered direct target. Ensure the scheduler's `PATH`
contains the required native harness executables and its working directory is accessible. Supply
the same declared connection variables and target connection setup as a successful manual resume.
Direct targets retain the original source connection authorization. Set credentials through your
scheduler's protected environment or the existing target connection setup, keeping secrets out of
crontabs and logs. A shell `GH_TOKEN`
is sent to a named target only with `--forward-gh-token`. Scheduling resumes does not itself suspend
local waits or recover lost controllers.

The Python SDK uses the same graph and workspace choices: `run.resume(from_checkpoint="C1")`
keeps current files; pass `discard_workspace_changes=True` to restore them.

Checkpoints hold raw provider transcripts and conversation files, up to 1 GiB per conversation.
They are kept and deleted with their checkpoint, deduplicated across its lineage, and never included
in workspace exports. Restoring replaces only that conversation's provider files, including later
turns still present locally. If files are missing, oversized, unsupported or cannot be restored,
the node starts a new conversation and the run log explains why. A failed continued turn follows
the node's attempt policy; its retry starts a new conversation. A sudden target loss can precede
the next snapshot boundary, so the last writer may run again. Local workspaces must be idle while
they are restored.

A local resume with `--discard-workspace-changes` restores the selected snapshot before any agent
starts. That preparation may take
up to 10 minutes. For larger workspaces or slower disks, set `ZEROSHOT_PREPARATION_TIMEOUT` to a
whole number of seconds from 1 to 86400 before `zeroshot resume`. When a restore fails, or its
extraction reaches that deadline, the error names the step that stopped and its elapsed time.
Restic operations normally have a 15-minute limit each. During restore, the remaining preparation
deadline replaces that limit, including when it allows more than 15 minutes; it is shared across
the preparation work rather than restarted for each operation.
Replacing the workspace files, once started, is allowed to finish. If it is still running 30 seconds
after the deadline, the resume is stopped with an error that names the deadline. Either way the run
stays recoverable.

A restore never changes the checkout before the complete snapshot is extracted. If a crash
interrupts it while it replaces files, the checkout can stay partially restored. A local
resume without restore consent is then refused until a restore completes, so no agent runs on a partial
checkout. Repeat the interrupted command; the refusal names it, and another selection is refused
until that restore completes. That resume removes the interrupted staging copy beside the
workspace and finishes the restore before any agent runs. Earlier releases also restored the latest
snapshot on a plain resume; complete such an interrupted restore with
`zeroshot resume RUN_ID --restart --discard-workspace-changes`, which installs the same pinned
snapshot again.

Local and Docker targets deduplicate checkpoints in a private Restic repository beside their run
storage and advertise `openengine.workspace-checkpoints/v1`. Run logs mark the start and completion
of each new workspace capture; reusing an unchanged snapshot adds no capture messages. Restic
failures keep the operation and failure stage or exit status in the ordinary error. When available,
that error points to an owner-private report under `diagnostics/` in the checkpoint repository.
Reports retain at most 4 KiB of redacted, control-safe stderr, including output received before a
timeout. Child output stays out of run logs and hosted responses. Local and direct-target owners
can read the report on the machine holding the repository.

They retain that repository only for a failed run and delete it after success. Force-stopping a
local run also deletes the repository and clears its checkpoint inventory, so it cannot list
checkpoints that can no longer be restored.
Local checkpoints never expire automatically. To free the space kept by a finished failed local
run, use `zeroshot discard-workspace RUN_ID`. It deletes checkpoint data and lists for the whole
run while keeping the checkout, ledger, logs and delivery recovery
state. A second call reports `discarded: false`. `zeroshot resume RUN_ID --restart` uses the current checkout,
with workspace checkpoints disabled; checkpoint selection and `--discard-workspace-changes`
are refused. A running or resuming lineage must be force-stopped first. An uncontinued suspension
must also be force-stopped, and an interrupted restore must be completed by repeating its resume.
Other lineages keep theirs. Named-target behavior is unchanged. Platform exposes recovery through
authenticated hosted run routes, so failed-run checkpoints remain available for 30 days after the
original capsule is removed. Platform resolves declared connections from their original references.
Direct-target resume reuses the original source connection authorization and resolves fresh values;
export `GH_TOKEN` again and pass `--forward-gh-token` when the run relied on the shell's token
instead of the target's stored `github` connection.

## Stop only with explicit intent

`force-stop` is the destructive run-lifetime command:

```console
zeroshot force-stop RUN_ID
```

The command asks the controller to stop active work and writes the resulting status as JSON. Read
status first if another operator may already have stopped the run, or if it may have completed.

`force-stop` waits up to 10 seconds for the local controller, or 100 seconds if the run has a
`teardown` script. On timeout it exits non-zero and names the run and the controller PID recorded at
readiness. The request stays queued and takes effect if the controller answers again. The command
does not kill the controller process.

Python follows the same rule. A timeout or task cancellation detaches observation;
`await run.force_stop()` changes the run lifetime.

## Suspend and continue

`zeroshot suspend RUN_ID` records a soft stop and returns the current status immediately.
Running nodes finish. A parallel or mapped group can also stop with branches parked at waits
or human requests once its runnable work drains. At the next checkpoint,
status becomes `suspended`, with `reason`, `node` and `createdAt`. The controller exits and releases
the workspace lock. A graph that finishes first keeps its ordinary result. Running status includes
`suspendRequested` after the request. Suspension requires checkpoint support; local controllers
retain continuation metadata even when workspace snapshots are disabled.

`zeroshot resume RUN_ID` returns the same `runId` and continues at the held node. It preserves
workspace changes and captured provider conversations; unsupported conversations start fresh.
A suspended wait continues only after its recorded deadline. Local and direct targets require an
explicit resume or due sweep. Checkpoint selection and restart rewind graph state. Named old
questions remain readable, while abandoned pending questions cannot be answered. Retrying the
same accepted answer by its question ID returns the original success without starting more work.
Force-stop settles eligible suspended work and removes its retained checkpoints; discard requires
an eligible stopped or completed run.

Foreground `run` and `watch` end with exit 0 at suspension. Use `zeroshot watch RUN_ID --follow`
to stay attached while someone answers or resumes the run. `logs` and read-only status commands
continue to work after the controller exits. Add `--target NAME` for the same controls on a direct
target. Hosts advertise suspension with `openengine.run-suspension/v1`.

## Vector record

Every run has one ordered, durable vector record under its original ID. Surviving requests and
answers appear once across recovery; genuine repeated executions remain distinct. Wait nodes
write `wait` with their due time. Private imported prerequisites are omitted.

```console
zeroshot vectors RUN_ID --limit 50
zeroshot vectors RUN_ID --after ENTRY_ID --limit 100
zeroshot vectors show RUN_ID ENTRY_ID
```

A page contains `runId`, `vectors` and an optional `nextAfter` cursor. Limits are 1 through 100.
`show` reads the complete entry; unknown IDs fail as not found. Both commands are read-only and
accept `--target NAME` where `openengine.run-vectors/v1` is advertised.

## Human requests

A human request pauses its branch. Other branches and map items can keep working or ask their
own questions. When every active branch is waiting, the run can suspend. Use
`zeroshot inbox list` to see the pending questions and their request IDs. Inspect a question with
`zeroshot inbox show RUN_ID --request-id ID` and answer it with
`zeroshot answer RUN_ID --request-id ID --input answer.json`. The file contains `signals` and
`output`. An answer continues a suspended run on its retained workspace or advances a running
branch. Keep using the original run ID. For a single suspended request, the
request ID is optional.
Deadlines default to 7 days and accept at most 30 days. A late answer starts the author's `timeout`
route and exits 1 with the request expiry. Reads never apply expiry. Add `--target NAME` for a target
that advertises `openengine.request-ask/v1`. See [Ask a person](ask-a-person.md).

In the browser, a request step shows its question and allowed answers. While the run waits, the
status line reads **Waiting for a person** with the question, and the step shows the deadline and
the `answer` command. When the deadline passes, the open view marks it and removes the answer hint;
expiry is recorded when the run takes its timeout route. Replay uses the selected position's
recorded time.
In the live run view, the same URL follows the answer and shows its accepted value and answerer. Replay keeps the
selected moment. A second question appears in order after the first answer. Earlier work keeps
its original logs and usage, and a checkpoint retry marks where the graph started again.

## Steer a run

```console
zeroshot steer RUN_ID "Prioritize the parser regression."
zeroshot steer RUN_ID --node e2e_tester "Use the E2E service on port 3000."
zeroshot steer RUN_ID --text-file direction.txt --target NAME
printf '%s' 'Check the Windows path too.' | zeroshot steer RUN_ID --text-stdin
```

Supply exactly one text source. An admitted, running or suspended run accepts direction.
Use the original run ID to steer the run, including after a resume or answer. Steering
keeps a suspended run suspended. Stopping runs and runs past the end of their graph refuse steering.

Use `--node NAME` to select the exact name of one agent in the run's admitted runtime plan.
The node need not have started: every mapped copy and future visit with that name is eligible.
Unknown names and non-agent nodes are rejected before recording direction. Without `--node`,
direction goes to every agent. Without `--target`, steering requires human authorization.
`--node` cannot be combined with `--network`. Both scopes default to `standing`; `--mode once`
delivers once per matching node instance.

A graph node can use `--target NAME` with any target advertising steering. The named target's
existing authentication and authorization decide which runs the caller may steer.

An agent publishing with `--network NAME` uses the original submission ID as `RUN_ID`.
The execution capability authorizes the publication and remains bound to its actual dispatch.
`--network` cannot be combined with `--target`.

With the default standing mode, every eligible agent conversation, including reviewers, receives each steer
at its next tool call or in its next prompt, whichever comes first. It cannot revise a tool call
already issued. At a tool call the steer arrives as a user message of its own on Claude Code,
Copilot, Pi and OpenCode: the harness hands it to the model after the tool call in progress and
keeps it in the conversation. Antigravity on a target receives it as a user message before its
next model call. A local Antigravity run takes the message only after the turn in progress ends
and answers it in a further turn. Codex receives the steer
with native hook context. Hermes
appends it as a plugin notice to the retained tool message. A steer of any permitted size arrives
whole. On Claude Code, a message sent while a subagent works reaches the node's own conversation when
the subagent returns. A message the harness never shows in the conversation is not counted as
received, and the steer is delivered with that conversation's next prompt instead. A steer that
reached a conversation is not delivered to it a second time, in either mode. A small model can
take a large message that arrives while it works for tool output and ignore it; steer again if a
direction was not followed. Once messages are consumed per node instance. Direction takes
precedence over authored instructions as guidance; permissions, output contracts, routing, runtime
bindings, graph hashes and limits remain unchanged. Delivery works with Active Memory off.
Standing steers last for the rest of the run, including continuations. Continued conversations keep receipts;
new conversations receive the standing direction. A lost acknowledgement can cause repeat delivery.

Text must be nonblank UTF-8, at most 262,144 bytes, with no NUL or control characters except tab,
newline and carriage return. Text is stored and shown as given: **do not put secrets in a steer**.

The command prints one JSON receipt. `zeroshot status RUN_ID` lists steers with recording times,
byte lengths, character-safe excerpts and receiving execution references. Receipts, status and
vector entries include `node` only when direction targets a node. A standing prompt receipt
is recorded when the turn carrying the steer starts and stays provisional until the turn succeeds; a
failed turn offers the steer in the next prompt, including after a continuation. A once prompt receipt is
recorded after successful provider completion. A tool-call receipt records the harness showing
the message, OpenCode storing it, Antigravity's hook handing it to a model call, Codex returning
hook context, or Hermes confirming the retained notice. Receipts track delivery.
The bounded listing reports omitted directions or older execution references. Read the complete
record and full text with:

```console
zeroshot vectors RUN_ID
zeroshot vectors show RUN_ID STEER_ID
```

The record includes `steer` and `steer_receipt` entries in event order. Add `--target NAME` to these
commands for a direct target advertising steering and run vectors.

### Send a peer message

A graph can declare [networks](../reference/cluster/graph.md#peer-networks) for selected agents.
An authorized publisher sends a message from its own running local execution:

```console
zeroshot steer "$ZEROSHOT_RUN_ID" --network review "The parser fix is ready for review."
zeroshot steer "$ZEROSHOT_RUN_ID" --network review --network implementers --mode standing \
  "Keep the Windows path in scope."
```

Repeat `--network` to address several networks. The command accepts the same text, file and stdin
sources as human steering. Each recipient receives the message once even when it belongs to
several selected networks. All mapped instances of a member node participate, including other
instances of the publishing node. The originating instance never receives its own message,
even after a retry, a fresh provider conversation or a resume.

Network messages default to `--mode once`: each recipient node instance receives one confirmed
delivery, and that receipt survives fresh provider conversations and run continuations. Use `--mode standing`
to keep guidance for the rest of the run, including continuations. Fresh conversations receive it again.
Human steering without `--network` keeps its standing default; `--mode once` selects a one-off
human direction.

Publishers receive their authorized network names and publication instructions in private context.
The host supplies an execution-scoped capability and records the origin itself; environment labels
do not grant publication access. Members outside the publisher set can receive messages but cannot
send them. The local CLI and RPC reject agent calls to the human broadcast form, including calls
with cleared execution labels or another local run as their destination. A caller outside the
authorized execution cannot publish a network message. Native execution permissions, including
OS account access, remain in effect.

Pending messages enter a recipient's next prompt or arrive at its next tool call, on the same
carriers as human steering and never inside a tool result. Sequential recipients
receive them once they start. A failed record read leaves the message pending for the next delivery
point. Publication never starts an agent, restarts a recipient
or wakes a suspended run. Peer messages carry their source as context;
they do not override authored instructions or grant permissions. Network destinations, mode and
origin remain in the vector record alongside the text and delivery receipts. Lost acknowledgements
can cause repeat delivery before the host confirms receipt. If publication reports an unknown
outcome, inspect the run vectors before sending the message again.
