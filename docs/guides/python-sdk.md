---
description: 'Use the typed asynchronous zeroshot Python SDK with local, direct and hosted targets. Install a platform wheel and submit a run.'
---

# Python SDK

`the-open-engine-zeroshot` is a typed asynchronous client for local, direct, and named hosted
targets. Each platform wheel contains the corresponding zeroshot executable, which keeps the client
and engine on one release line.

## Install and run

Install from PyPI with Python 3.11 or newer. Pip selects the wheel for your OS and CPU:

```console
python -m pip install the-open-engine-zeroshot
```

Supported platforms are Linux x64/ARM64, macOS Intel/Apple silicon, and Windows x64.

Local Windows callers inside non-breakaway Jobs can use `LocalTarget(controller="contained")`.
The default is `"detached"`. This launch policy also applies to resume and answer; it does not change
Linux/macOS launches or named targets. Caller Job policy governs abrupt host closure, so contained
mode promises neither caller-exit termination nor survival.
Closing an observing SDK/CLI process alone does not establish controller loss. Use
`Run.force_stop()` for explicit descendant cleanup; see [local control](observe-and-control.md).

Import the package as `zeroshot`:

```python
import asyncio

from zeroshot import Client, UniformRuntime


async def main() -> None:
    runtime = UniformRuntime(
        harness="codex",
        provider="openai",
        model="PROVIDER_MODEL_ID",
        effort="high",
    )

    async with Client(runtime=runtime) as client:
        result = await client.run(
            "Add JSON status output and cover it with focused tests.",
            cwd="/path/to/folder",
            wait_timeout=21_600,
        )

    result.raise_for_failure()


if __name__ == "__main__":
    asyncio.run(main())
```

Opening a client captures the current folder; the default preset is `Preset("software-change")`.
An omitted delivery selector uses the native template default: a PR for `software-change`, a comment
for `pr-review`, `code-review` and `issue-review`. PR publication requires Git and credentials for a
[supported forge](forge-delivery.md). Local delivery can reuse native `gh` or `glab` login.
Use `Preset("software-change", delivery="none")` for local changes without publication.
Per-run `cwd=` paths resolve from that captured folder, or `LocalTarget.workspace` when supplied.
Local graphs without Git delivery accept plain folders. Push needs committed Git and a remote.
`run()` submits once and waits; `submit()` returns a durable `Run` handle immediately.

Run input has the same [submission and node-input limits](../getting-started/first-run.md#1-write-the-task)
as the CLI: 2 MiB for the stored submission and 1 MiB for each node's serialized start record,
including its input and bookkeeping. A local early size refusal raises `InvalidRequestError` with
code `submission.too_large`. A node-input overflow fails the admitted run with a size diagnostic.

## Select MCP tools

On a [compatible target](../reference/target-runtime.md#managed-mcp), pass server keys and
tuples of exact tool names. A uniform runtime gives the selection to every authored agent.
Use a [per-node runtime plan](../reference/runtime-plan.md#mcp-servers-and-tools) to give
reviewers a smaller selection. The string `"*"` includes tools added later.

```python
from zeroshot import UniformRuntime

runtime = UniformRuntime(
    harness="codex",
    provider="openai",
    model="PROVIDER_MODEL_ID",
    mcp={"issues": ("get_issue", "list_issues"), "docs": "*"},
)
```

## Manage named targets

`Client.list_runs()` returns a tuple of retained run summaries. For hosted targets it follows
inventory cursors on the same target, up to 10,000 entries and 1,024 requests. An invalid or refused
page raises an error without returning a partial inventory. Local and direct listings use one call.
The CLI's hosted `list` prints one newest-first page; use `--limit` (1–50, default 20) and pass
`nextCursor` back with `--cursor` to read older runs. Hosted listing requires a host advertising
pagination support.

`Client.list_targets()` returns a tuple of typed `NamedTarget` records with `name`, `origin` and
`kind` (`hosted` or `direct`), including the built-in `platform` target. It shares the local
registry used by `zeroshot target list` and returns no login data. These operations use the user's
local registry independently of the client's selected run target, and do not contact a target.

```python
from zeroshot import Client


async def remove_old_target() -> None:
    async with Client() as client:
        for target in await client.list_targets():
            print(target.name, target.origin, target.kind)
        receipt = await client.remove_target("old-target")
        print(receipt.name, receipt.removed)
```

`remove_target()` returns `TargetRemoveResult` after deleting the registration, stored login and
saved resume permissions. It raises `InvalidRequestError` for `platform` or an unknown name.
Removal does not stop remote runs. Configure replacements with `zeroshot target add` and, for hosted
targets, `zeroshot target login`.

## Use a local Git worktree

Pass `worktree=True` to `run()` or `submit()` to create a retained Git worktree on a managed run
branch, leaving the invoking checkout in place. The default is `worktree=False`.
An omitted `worktree_base`, or `worktree_base="local"`, starts at the invoking checkout's exact HEAD.
Use `worktree_base="remote"` to fetch and start at that branch's upstream; an upstream is required:

```python
from zeroshot import Client, UniformRuntime


async def submit_isolated(runtime: UniformRuntime) -> None:
    async with Client(runtime=runtime) as client:
        run = await client.submit(
            "Update the parser.",
            cwd="/path/to/repository",
            worktree=True,
            worktree_base="remote",
        )
        print(run.id)
```

Only committed files from the selected base are included. Uncommitted changes, untracked files,
and installed dependencies are not copied, and Zeroshot performs no dependency setup.
Worktrees remain after the run; when finished, inspect them with `git worktree list` and remove the
chosen worktree explicitly with `git worktree remove PATH`.

These options apply only to local execution. Native preflight rejects `worktree=True` with
`DirectTarget` or `HostedTarget`, a base without `worktree=True`, and bases other than `local` or
`remote`, before target contact or controller startup.

## Watch a submitted run

For delivery-free file work, use `RunRequest(workspace=True)` or the same `workspace=True` string
submission option. Local placement defaults to the selected folder in place; `copy_workspace=True`
uses a disposable managed copy, and `workspace_seeds=("user:PATH",)` seeds a managed workspace.
Named targets use managed placement. See [file workflows](file-workflows.md) for the complete
example, async file operations, filepath answers, result artifacts and explicit disk cleanup.

```python
from zeroshot import Client, UniformRuntime


async def observe(runtime: UniformRuntime) -> None:
    async with Client(runtime=runtime) as client:
        run = await client.submit("Update the parser.")
        status = await run.status()
        async for event in run.watch(after=status.cursor):
            delivery = event.delivery_status
            if delivery is not None:
                print(delivery.state, delivery.url, delivery.checks, delivery.merge_queue)
```

Status, watch and list snapshots expose the last confirmed Git observation as `delivery_status`.
It stays available while a worker repairs a failed check. It is `None` before the first confirmed
push or when the target does not report delivery. The [delivery fields](observe-and-control.md)
refer to the observed head, which can differ from the current workspace.

A `RunWaitTimeout` carries the still-active run handle, and cancelling the Python task detaches in
the same way. The run continues in both cases.

Each entry in `status.active_executions` can expose `started_at` and, while a provider
retry is scheduled, `provider_retry_at`. Both use Unix milliseconds. Statuses
yielded by `run.watch()` also expose optional `recorded_at` for the event producing that notification.
Both use Unix milliseconds, remain `None` when unknown, and are not precise provider measurements.
Imported history reports its import time rather than its original execution time. Use `cursor` for
ordering and resumption, and `execution` to distinguish retries and simultaneous mapped executions.

## Run on a direct target

Local execution uses `LocalTarget`. Repository-mode Docker/direct and hosted runs require a committed Git
source, selected from the client workspace or per-run `repository=`, `branch=`, and `revision=`.
`repository=` accepts a credential-free HTTPS/SSH Git URL or GitHub `owner/name` shorthand;
`source_connection=` selects a named connection used only for Git checkout and delivery:

```python
from zeroshot import Client, DirectTarget, UniformRuntime


async def run_direct(runtime: UniformRuntime) -> None:
    target = DirectTarget("http://127.0.0.1:8080")

    async with Client(target=target, runtime=runtime) as client:
        result = await client.run("Update the parser.")

    result.raise_for_failure()
```

Direct and hosted targets resolve GitHub access from their own stored `github` connection, and the
client does not send `GH_TOKEN` to them. Pass `forward_github_token=True` to `Client` to send the
submission environment's `GH_TOKEN` with runs and stacks instead, for example to a direct target
with no stored connection. The submission then fails when `GH_TOKEN` is unset.

## Submit a hosted stack

Log in with the CLI first, then pass that target's local name to `HostedTarget`. A stack is an
atomic, immutable DAG of runs over one explicit repository, base branch, and hosted profile,
submitted at once. `delivery` chooses how it lands:

- `"merge"`: the profile contains exactly one Git merge delivery node
  (`builtin.git-delivery.merge@2` or `@3`). Each run merges into the base branch before its
  dependents start, and a run may need several others.
- `"stacked_pull_requests"`: the profile contains exactly one `builtin.git-delivery.pr@2` node.
  zeroshot turns the runs into one linear stack: each run needs exactly the run before it, in
  dependency order with ties broken by run name. Each run opens a pull request against the previous
  run's branch, the first against the base branch, and nothing is merged.

In both modes, agent bindings must not declare `GH_TOKEN`; only the Git delivery binding may.

```python
from datetime import UTC, datetime, timedelta

from zeroshot import Client, HostedTarget, StackRequest, StackRun


async def submit_release_stack() -> None:
    request = StackRequest(
        title="Release checkout update",
        repository="the-open-engine/zeroshot",
        branch="main",
        profile="org:software-change",
        delivery="merge",
        expires_at=(datetime.now(UTC) + timedelta(days=1)).isoformat(),
        runs={
            "backend": StackRun(input={"task": "Update the API."}),
            "frontend": StackRun(input={"task": "Update the client."}),
            "integrate": StackRun(
                input={"task": "Verify the combined changes and run the release tests."},
                needs=("backend", "frontend"),
            ),
        },
        submission_key="checkout-release-1",
    )

    async with Client(target=HostedTarget("platform")) as client:
        stack = await client.submit_stack(request)
        status = await stack.wait(wait_timeout=21_600)

    if not status.succeeded:
        raise RuntimeError(f"stack ended as {status.state}")
```

With a pull-request delivery profile and `delivery="stacked_pull_requests"`, the same runs become
the chain `backend`, `frontend`, `integrate`: three pull requests, each targeting the branch of the
one before it.

Submission is atomic, and every run receives a stable run ID. `needs` gates readiness only; stack
runs have no output interpolation or shared mutable input. Once its dependencies are delivered,
Platform materializes the run against an exact source branch and revision. When materialization
completes, `readyAt` is set and the run's queue deadline is the earlier of stack expiry and seven
days after `readyAt`. With merge delivery, a merge conflict is repaired by the conflicting run
itself in the same checkout and delivery loop. A descendant cannot repair a failed predecessor; it
ends as `dependency_failed`. The v1 API has no aggregate event stream, so `Stack.watch()` polls and
yields changed snapshots. [Submit a stack](stacks.md) covers delivery modes and reviewing a stacked
pull-request chain.

## Pass exact protocol documents

`GraphSpec` and `RuntimePlan` wrap exact JSON mappings without loss. Python neither copies the Rust
schemas nor applies its own semantic checks:

```python
from collections.abc import Mapping
from typing import Any

from zeroshot import Client, GraphSpec, RunRequest, RuntimePlan


async def submit_exact(
    client: Client,
    graph_document: Mapping[str, Any],
    runtime_document: Mapping[str, Any],
) -> None:
    request = RunRequest(
        title="Repair checkout",
        graph=GraphSpec.from_dict(graph_document),
        initial_input={"ticket": "OE-123"},
        runtime=RuntimePlan.from_dict(runtime_document),
        submission_key="oe-123-attempt-1",
    )

    result = await client.run(request)
    result.raise_for_failure()
```

An opaque `RuntimePlan` may carry [per-node lanes](../reference/runtime-plan.md#per-node-lanes) and
passes through unchanged, while `UniformRuntime` applies one lane to every agent node.
For local execution, set `worktree=True` and optional `worktree_base` on the `RunRequest` itself.
A complete request cannot be combined with string-submission overrides.

Before starting a local controller or contacting a direct target, the bundled executable performs
the same preflight as the CLI.

The [Python API reference](../reference/python.md) documents the public client surface.

Keep the original `Run.id` and handle through answers, resume, failure and replay. Status,
logs, vectors and checkpoints are addressed by that same run ID. Stream cursors are opaque:
pass them back unchanged. `run.watch()` returns at a suspension; use `follow=True` to continue
across handoffs. `Run.wait()` raises `RunSuspendedError` with the original handle at a current suspension.

Read a question with `question = await run.request(request_id=q)` and answer with
`await run.answer(answer, request_id=question.request.id)`. After acceptance, read the same Q:
`detail.answer` preserves the accepted JSON and `detail.answered_by.display_name` gives the
answer-time label. Use `answered_by.kind` and `answered_by.id` together to identify a responder.
For a private child request, `kind == "run"` identifies the direct supervisor by its logical run ID.
Other kinds may omit the ID. Display `answered_by.display_name` for unfamiliar kinds. An identical retry returns the original success; a conflicting
answer fails without changing the winner. Existing answers with no identity evidence show
“Answerer unknown”. Local callers without a verified identity show “Unidentified local caller”.

`await run.resume(operation_key="my-recovery")` delegates recovery selection to the target.
Hosted workspace recovery requires a retained operation key for non-answer recovery. Reuse the
same key and arguments after a lost reply. Select an exact checkpoint with `from_checkpoint="C1"`
or the original graph entry with `restart=True`. `await run.checkpoints()` lists surviving
checkpoints. `await run.export_workspace("workspace.tar", from_checkpoint="C1")` exports C1 exactly.

Recovery keeps the exact current workspace. Pass `discard_workspace_changes=True` to restore
checkpoint files, or original prepared files with `restart=True`. Unsupported keep choices fail
before mutation; canonical errors never trigger another recovery mode.
`await run.export_workspace("workspace.tar", from_checkpoint="C1")` uses the independent export
capability and exact selection. Removed checkpoints fail without substitution.
Read the ordered vector record with `await run.vectors(after=None, limit=50)` and a complete
entry with `await run.vector(id)`. Both use the client's selected target.

`await run.discard_workspace()` returns whether retained data was deleted. For a finished local
run it frees the recovery lineage's checkpoints, including those of failed runs, while keeping
the checkout, ledger, logs and delivery recovery state. `await run.resume()` still uses the current
checkout; checkpoint restore is no longer available. Named targets keep their existing retained
workspace discard behavior.

## Answer a human request

`await client.inbox(after=None, limit=50)` returns an `InboxPage` with requests and `next_after`.
Poll the inbox while the run is active to catch questions as soon as the host lists them.
`Run.wait()` raises `RunSuspendedError` only when the run actually suspends. A question can
be answered or reach its deadline before then.
`question = await run.request()` reads the question, its answer contract, deadline, state,
and request identity. Keep `question.request.id` when displaying a question to someone.
The request ID is required when answering, including retries after the run has continued.
`question.request.values` contains the exact additional typed inputs selected by the request node,
including complete issue records. These are the prepared values; later state edits do not replace
them. Requests created without selections expose an empty mapping.

```python
async def approve(run, question):
    continued = await run.answer(
        {"signals": {"decision": "approved"}, "output": {"feedback": ""}},
        request_id=question.request.id,
    )
    assert continued.id == run.id
    return continued
```

`RunStatus.request` also carries the human request when suspended. Named targets need
`openengine.request-ask/v1`. Answers follow resume's credential and forwarding rules.
An identical retry returns the original success. Conflicting, invalid and late answers raise the
existing CLI command error with its message. A late answer still takes the authored `timeout` route.
Deadlines default to 7 days and have a 30-day maximum; inbox reads never apply them.
See [Ask a person](ask-a-person.md).

## Standing direction

`steer = await run.steer("Prioritize the parser regression.")` records standing direction without
continuing a suspended run. Use `await run.steer(text, mode="once")` to deliver once per node instance;
`mode="standing"` delivers per provider conversation and remains the default. `RunStatus.steers` from
`Run.status()` exposes excerpts, message modes, optional network origin metadata and recorded
receiving executions; statuses streamed by `Run.watch()` omit them. `omitted_steers` reports the
bounded listing's omissions. Delivery occurs at the next eligible tool callback or prompt, using
the [same rules as CLI steering](observe-and-control.md#steer-a-run).
`await run.vector(steer.id)` reads its full text, and
`await run.vectors()` includes `steer` and `steer_receipt` entries. Direction is limited to 262,144
UTF-8 bytes and is stored as given; do not include secrets. Existing SDK error types report refusals.

## Run handoffs

For a local [Handoff or Trigger](run-handoffs.md), pass
`bind_environments=(("linux", "linux.json"),)` to `RunRequest` or to a string
submission. On a supported target, use its saved environment names. A suspended
Handoff exposes `child_run_id` and `handoff_children` on the run observation.
