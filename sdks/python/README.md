# Zeroshot Python SDK

Install from PyPI with Python 3.11 or newer:

```console
python -m pip install the-open-engine-zeroshot
```

Import the package as `zeroshot`. Pip selects the wheel for your OS and CPU.
See the [Python SDK guide](https://zeroshot.sh/docs/current/guides/python-sdk/) for setup and examples.

zeroshot is the open-source engine for building software factories for coding agents. Its workflow engine orchestrates coding agents through a graph of implementation, code review, testing and repair. `zeroshot` is a
typed async client for its run engine. Each platform wheel contains the
matching `zeroshot` executable. Python supplies async calls and typed result objects; the executable
remains authoritative for graph validation, run state, template expansion, and runtime/provider
rules.

```python
import asyncio

from zeroshot import Client, UniformRuntime

async def main() -> None:
    runtime = UniformRuntime(
        harness="codex",
        provider="openrouter",
        model="PROVIDER_MODEL_ID",
        effort="max",
    )

    async with Client(runtime=runtime) as client:
        result = await client.run(
            "Implement the requested change and run the relevant tests.",
            wait_timeout=21_600,
        )

    result.raise_for_failure()


if __name__ == "__main__":
    asyncio.run(main())
```

`Client()` defaults to `LocalTarget()` and `Preset("software-change")`, but it never guesses a
harness, provider, or model. `run()` submits one durable graph run and waits for its terminal result.
`submit()` returns a `Run` immediately for status, resumable watch/log streams, waiting, or durable
force-stop control.

For local Windows hosts that forbid Job breakaway, select `LocalTarget(controller="contained")`.
The default is `"detached"`. The setting applies to submission, resume and answer. Contained mode
retains native caller Job policy and runtime-owned descendant cleanup; it promises neither
termination with the caller nor survival of host closure. Closing an observing CLI alone does not
establish controller loss. Use `Run.force_stop()` for explicit cleanup. Linux/macOS launch behavior
is unchanged.

## Local, direct, and hosted targets

Local runs use the folder captured when the client opens. Set `LocalTarget.workspace` or per-run
`cwd=` to select another folder; relative `cwd` paths use that captured workspace. Agents write in
place. Without Git delivery, plain folders work; push needs committed Git and a remote, while PR
and merge need a supported forge (GitHub today).

```python
from zeroshot import Client, UniformRuntime


async def run_local(runtime: UniformRuntime) -> None:
    async with Client(runtime=runtime) as client:
        result = await client.run(
            "Update the parser.",
            cwd="/path/to/repository",
            worktree=True,
        )

    result.raise_for_failure()
```

`worktree=True` creates a retained Git worktree on a managed branch for local execution; it is also
accepted by `submit()`. It defaults to `False` (run in place). Omitting `worktree_base`, or setting
it to `"local"`, starts at the invoking checkout's exact HEAD. Set `worktree_base="remote"` to fetch
and start at the invoking branch's upstream, which must exist. Only committed files are included;
uncommitted changes, untracked files and dependencies are not copied, and dependencies are not
installed. Worktrees remain after completion: use `git worktree list` and explicitly clean up with
`git worktree remove PATH` when finished.

Native preflight rejects a base without `worktree=True`, unsupported bases, and `worktree=True`
with `DirectTarget` or `HostedTarget`, before target contact or controller startup.

For an unauthenticated Docker deployment or another direct target, select `DirectTarget`:

```python
from zeroshot import Client, DirectTarget, UniformRuntime


async def run_direct(runtime: UniformRuntime) -> None:
    target = DirectTarget("http://127.0.0.1:8080")

    async with Client(target=target, runtime=runtime) as client:
        result = await client.run("Inspect the repository and report success.")

    result.raise_for_failure()
```

Docker/direct and hosted targets require a committed Git source. Per-run `repository=` accepts a
credential-free HTTPS/SSH Git URL or GitHub `owner/name`; `branch=` and `revision=` override source
selection. `source_connection=` selects a named connection used only for checkout and delivery.

`HostedTarget` reuses a named target and login from the CLI. A stack is an atomic, immutable DAG
of runs over one repository, base branch, and hosted profile, submitted at once. `delivery` chooses
how it lands:

- `"merge"`: the profile contains exactly one Git merge delivery node
  (`builtin.git-delivery.merge@2` or `@3`). Each run merges into the base branch before its
  dependents start, and a run may need several others.
- `"stacked_pull_requests"`: the profile contains exactly one `builtin.git-delivery.pr@2` node.
  Zeroshot turns the runs into one linear stack: each run needs exactly the run before it, in
  dependency order with ties broken by run name. Each run opens a pull request against the previous
  run's branch, the first against the base branch, and nothing is merged.

In both modes, agent bindings must not declare `GH_TOKEN`; only the Git delivery binding may.

```python

from datetime import UTC, datetime, timedelta

from zeroshot import Client, HostedTarget, StackRequest, StackRun


async def run_stack() -> None:
    request = StackRequest(
        title="Release checkout update",
        repository="the-open-engine/zeroshot",
        branch="main",
        profile="org:software-change",
        delivery="merge",
        expires_at=(datetime.now(UTC) + timedelta(days=1)).isoformat(),
        environment={"variables": {"CI": "true"}},
        runs={
            "backend": StackRun(
                input={"task": "Update the API."},
            ),
            "frontend": StackRun(
                input={"task": "Update the client."},
                environment={},
            ),
            "integrate": StackRun(
                input={"task": "Verify the combined changes and run the release tests."},
                needs=("backend", "frontend"),
                environment={
                    "variables": {"RELEASE_CHECK": "true"},
                },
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

The `backend` run inherits the shared environment containing `CI`.
The `frontend` run explicitly selects the empty Base environment using
`environment={}`. The `integrate` run uses its own environment containing
`RELEASE_CHECK`, completely replacing the shared definition rather than
merging with it.

If neither the stack nor an individual run specifies an environment,
the hosted target selects its default. Credentials must be provided
through target connections, not embedded in environment definitions.


With a pull-request delivery profile and `delivery="stacked_pull_requests"`, the same runs become
the chain `backend`, `frontend`, `integrate`: three pull requests, each targeting the branch of the
one before it.

Stack input is static JSON. A dependency controls when a run may start; it doesn't copy output into
another run. Run IDs are assigned once during atomic submission. Once its dependencies are
delivered, Platform materializes a run against an exact source branch and revision. When
materialization completes, `readyAt` is set and the run's queue deadline is the earlier of stack
expiry and seven days after `readyAt`. With merge delivery, a merge conflict is repaired by the
conflicting run itself in the same checkout and delivery loop. A descendant cannot repair a failed
predecessor; it ends as `dependency_failed`. `Stack.watch()` polls the aggregate Platform status and
emits changed snapshots because the v1 stack API has no streaming endpoint. The stacks guide in the
Zeroshot documentation covers delivery modes and reviewing a stacked pull-request chain.

## Exact graph and runtime control

Use `GraphSpec` and `RuntimePlan` to pass exact JSON values unchanged. Python does not traverse or
validate either document:

```python
from collections.abc import Mapping
from typing import Any

from zeroshot import GraphSpec, RunRequest, RuntimePlan


def exact_request(
    graph_document: Mapping[str, Any],
    runtime_document: Mapping[str, Any],
) -> RunRequest:
    return RunRequest(
        title="Repair checkout",
        graph=GraphSpec.from_dict(graph_document),
        initial_input={"ticket": "OE-123"},
        runtime=RuntimePlan.from_dict(runtime_document),
        submission_key="oe-123-attempt-1",
    )
```

`await client.list_presets()` and `await client.get_preset(...)` query the bundled Rust catalog.
The Python package contains no copied preset registry, provider/model registry, graph schema, or
semantic validator. Every submission runs the executable's preflight before a local controller
starts or a direct target is contacted.
Local `RunRequest` values also accept `worktree=True` and optional `worktree_base="local"` or
`"remote"`. Set them on the request itself; complete requests cannot be combined with
string-submission overrides.

## Durable observation

`Run.watch(after=..., follow=True)` keeps watching across suspensions.
`Run.watch(after=...)` and `Run.logs(after=..., execution=...)` resume strictly after opaque native
cursors. A `wait_timeout` expiry raises `RunWaitTimeout` carrying the still-active `Run`; cancelling
the Python await also detaches without stopping it. Use `Run.force_stop()` to terminate it. Each `LogEvent.timestamp` is the positive, JavaScript-safe Unix epoch
millisecond captured at the producer and preserved unchanged by durable replay.

Keep `Run.id` through answers, resumes, and retries. `await run.status()` reports `part_id` and
`current_part_id`. Select one part with `client.get_run(run.id, part_id=part_id)`. Log and status
events report the part that produced them. A logical watch follows part changes. Waiting raises
`RunSuspendedError` when the current part suspends. To answer the exact question you displayed,
use `question = await run.request()` and `await run.answer(answer, request_id=question.request.id)`.
The returned handle keeps the logical ID and records the new current part. Hosted v2 requires
`request_id`. Local/direct targets and hosted v1 also support serial answers, retaining the last
observed head guard so a delayed answer cannot answer a later question.

Hosted recovery discovers v1/v2 before selecting a physical execution. On v2, `await run.resume(operation_key="my-recovery")`
uses server selection; `from_checkpoint="C1"` rewinds and `restart=True` restores the original
prepared root. The SDK requires `operation_key` on v2; omission refuses before writing. Generate
and retain the key before calling `resume`, then retain identical arguments for retries after
a lost response. A new key is a deliberate new operation. Observed status never silently pins v2;
`part_id=...` is explicit. `await run.checkpoints()` lists surviving run-scoped checkpoints, and
`await run.export_workspace("workspace.tar", from_checkpoint="C1")` downloads that exact selection.
The standalone CLI can generate a key and prints it before its first write.
Current v1 deployments keep identified legacy behavior and reject v2-only keys before writing;
v2 failures never trigger a downgrade. Local, direct (including named direct targets), and hosted
v1 resumes retain the last observed head guard. Local/direct checkout safeguards remain in force.

`await run.discard_workspace()` uses the client's target and returns whether retained data was
deleted. For a finished local run it frees the recovery lineage's checkpoints while preserving
the checkout, ledger, logs and delivery recovery state. `Run.resume()` keeps using the current
checkout. Named targets discard their retained workspace as before.

## Environment values

With `environment=None`, submission values come from `os.environ`. An explicit mapping replaces
ambient credential variables; native saved connections and local harness login still apply.
Zeroshot selects declared runtime and source-connection fields; transport credentials stay outside
agent environments unless independently declared by a node. The executable owns provider defaults.

## Packaging and versions

The package is released only as platform wheels because each wheel bundles one matching native
executable; there is no first-run download, Node dependency, PyO3 ABI, or auth dependency. The
distribution name is `the-open-engine-zeroshot`, the import package remains `zeroshot`, and
`py.typed` is included.

An SDK release tag is `zeroshot-python-vZEROSHOT_SDK`, for example
`zeroshot-python-v8.0.0_1`; its PEP 440 package version is `8.0.0.post1`. Revision `1` is released
automatically after the corresponding Zeroshot release. Later SDK-only revisions may be released
independently against the same immutable Zeroshot release.

## Standing direction

`steer = await run.steer("Prioritize the parser regression.")` records standing direction without
continuing a suspended run. Use `await run.steer(text, mode="once")` to deliver once per node instance;
`mode="standing"` delivers once per provider conversation and remains the default. `RunStatus.steers`
exposes excerpts, message modes, optional network origin metadata and confirmed receiving executions;
`omitted_steers` reports the bounded listing's omissions. Each agent conversation receives a steer
at its next tool call or prompt. `await run.vector(steer.id)` reads its full text, and
`await run.vectors()` includes `steer` and `steer_receipt` entries. Direction is limited to 262,144
UTF-8 bytes and is stored as given; do not include secrets. Existing SDK error types report refusals.

## File workflows

The async client also delegates `stage_file`, `upload_file`, `list_files`, `download_file`,
`remove_file` and `cleanup` to the packaged CLI, returning its JSON receipts. These operations
use the client's local, direct or named target and stream bytes outside run JSON. Unsupported
targets fail with the existing typed native error; cancellation reaps the CLI child.

`RunRequest(workspace=True)` selects file work without a Git source. Local placement defaults to
in-place; `copy_workspace=True` freezes a managed copy. `workspace_seeds=("user:PATH",)` or
`workspace_placement="managed"` selects a managed workspace; named targets are always managed.
File inputs and answers use managed copies independently of workspace placement.

`RunResult.artifacts` contains explicit final publications, including for a null result.
`(await run.request()).request.artifacts` contains authorized request attachments; ordinary status
omits them. A managed reference's `address.scope.runId` identifies the producing part for
`download_file(path, output, run_id=...)`. A local reference denotes a live path on the local
machine. `cleanup(all=True)` removes the age filter for eligible publications/checkpoints;
it preserves pending work, library files, live local outputs and ledgers.

See [the complete example](examples/file_workflow.py) and the
[file workflow guide](https://zeroshot.sh/docs/current/guides/file-workflows/) for target selection,
current-byte capture, lifetimes and CLI equivalents.
