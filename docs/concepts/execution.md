---
description: 'Your graph decides what runs next. Learn how zeroshot checks results, routes review feedback and enforces retry limits.'
---

# How execution works

Your graph decides what runs next. After each step, zeroshot validates the result, updates the
shared state and follows the graph's rules. Agents cannot add steps or increase retry limits.

For example, a graph can send a worker's change to two reviewers, return rejected work for repair
and stop after four attempts. The reviewers judge the change; zeroshot enforces the route and limit.
[Build a review loop](../guides/review-loop.md) implements that example.

## Before a run starts { #the-run-boundary }

A run needs four inputs:

| Input         | Purpose                                                       |
| ------------- | ------------------------------------------------------------- |
| Title         | Identifies the run in lists and status output                 |
| Graph         | Defines steps, shared state, routes, limits and results       |
| Initial input | Supplies the task in the format the graph expects             |
| Runtime plan  | Chooses each agent's harness, provider, model and connections |

Before starting a local controller or submitting to a target, zeroshot checks the graph, runtime
bindings and input. For a target-stored profile, it fetches the profile first. A capable host expands
[saved-profile imports](../reference/target-runtime.md#saved-profile-imports) from its authorized
snapshot and performs complete admission. `--validate-only` checks profiles without starting a run;
it refuses remote imports, which require host admission.

## File workspaces

Repository mode remains the default. Select `--workspace` for a graph without Git source requirements. Locally, this uses the exact current folder (or `--cwd DIR`) in place,
including a subfolder inside a Git checkout. Your edits remain there after the run. Checkpoints
retain graph progress separately: resume uses the same folder's current contents and cannot
restore an earlier version of your files.

Continue a suspended in-place run with `zeroshot resume RUN_ID`. After failure, use
`zeroshot resume RUN_ID --restart` to keep the current folder contents; in-place runs have no
restorable entry checkpoints. Managed runs select the newest surviving checkpoint while keeping current files;
`--discard-workspace-changes` explicitly restores files too.

Use `--workspace --copy-workspace` to freeze that folder's contents and executable bits into a
disposable managed copy. Linked worktrees and other external Git administrative pointers are refused; use in-place
placement or select files without Git metadata. To start empty, use
`--workspace --workspace-placement managed`. Add repeated
`--workspace-seed user:PATH` or `--workspace-seed org:PATH` options to seed it from target files;
append `#MEMBER` to select a file or subfolder inside a stored folder. Each file keeps its basename,
and each folder keeps its name and subtree. Duplicate basenames are refused. Accepted inputs stay
available when the library changes or disappears.

Named Docker and hosted targets use managed placement and require workspace capability support.
Startup runs after inputs are installed. Graph recovery keeps the current managed copy. Explicit discard restores checkpoint files, or
the original prepared files at root. Successful or explicitly
stopped managed runs dispose their copy and release input pins; failed and suspended runs retain
the inputs needed for recovery. Workspace mode uses graph memory. Issue and comment nodes can publish to an authorized destination.
Git delivery, Git source flags and environment context repositories require repository mode.

## Graph nodes

`step` and `verifier` nodes do the work. Groups control their execution:

| Group                | Behavior                                           |
| -------------------- | -------------------------------------------------- |
| `seq`                | Runs children in order                             |
| `choice`             | Selects a branch from the declared signals         |
| `par`                | Runs branches concurrently and joins their results |
| `loop`               | Repeats a body within a fixed limit                |
| `map`                | Runs a bounded body for array items                |
| `succeed` and `fail` | End the graph                                      |

Routes and conditions are structured data, not executable code or prompt instructions.
The [graph contract](../reference/cluster/graph.md) defines their fields.

## Which checks are deterministic

The engine enforces the order, routes and retry limits. What a step decides depends on its
binding. Agent steps and verifiers are model judgement. A `step` or `verifier` can instead run a
[script](../reference/runtime-plan.md#script) you own, which takes the node's JSON input and
returns typed output. Script verifiers also return declared signals for graph routing and typed
diagnostics. A non-zero exit is an error, and the graph's error and retry rules apply.
Scripts run locally or on targets that advertise `openengine.script-bindings/v1`.

Outside the graph, delivery waits on your CI and required checks and cannot override them, and
local runs can add a [delivery check command](delivery-validation.md).

## How results choose the next step { #state-reduction-chooses-the-next-step }

Each agent returns a value through its declared output channel. zeroshot validates that value,
updates state using the graph's bindings, then evaluates what runs next.

In a repair loop, a reviewer returns a decision and feedback. The graph routes an acceptance
onward or a rejection back for repair. `maxIterations` still applies if an agent asks to continue.

## Working in parallel { #concurrent-workspace-changes }

Parallel agents share a workspace. Coordinate writers so they do not overwrite each other's
changes, and place reviewers after the writers when they need the finished result. Reviewers see
the same dependencies, generated files and services as workers.

Put Git delivery after all writing and review branches have joined. Graph validation rejects
concurrent delivery alongside another executable node, or inside a map that can have multiple items.

## Separate local runs

A local run in repository mode holds an exclusive lock on its checkout. A second run in that
checkout is refused while the first is running or waiting in place, even when `--cwd` selects a
different subfolder. An in-place wait keeps the controller and lock;
[suspension](../guides/observe-and-control.md#suspend-and-continue) releases the lock after controller
cleanup.

To run several local runs concurrently, use `--worktree` for each run so each gets a separate
retained worktree. See [local forge setup](../guides/forge-delivery.md#local-setup) for preparation,
branch selection and cleanup. With `--workspace`, the workspace is the exact selected folder,
including a subfolder inside a Git checkout, as described under [File workspaces](#file-workspaces).

## Run history and cleanup { #durable-run-state }

Each run has an ID and a SQLite ledger. Closing the terminal, disconnecting a client or cancelling
a Python `await` does not stop the controller. Reconnect to inspect the run or stop it explicitly;
see [Observe and control runs](../guides/observe-and-control.md).

The controller cleans up execution activity when the run ends. Cleanup guarantees differ by OS;
[process cleanup](../reference/execution.md#process-cleanup) describes detached child processes.

## Built-in templates are ordinary graphs

Use a built-in graph as it is, or export it to make your own:

```console
zeroshot template list
zeroshot template show software-change
```

`template show` prints a tree, marking executable nodes with `*`. Add `--json` or redirect stdout
to export the complete `GraphSpec`.

| Template          | Purpose                                                   |
| ----------------- | --------------------------------------------------------- |
| `software-change` | Implement, review, repair and deliver a change            |
| `single-worker`   | Run one agent without a review loop                       |
| `pr-review`       | Review a PR and post a concise comment                    |
| `code-review`     | Review a PR in depth and post verified findings           |
| `code-review-focused` | Review a PR for bugs, regressions and costly inefficiencies |
| `issue-review`    | Review an issue proposal                                  |
| `auto-research`   | Run experiments and retain results accepted by a reviewer |

`software-change` opens a PR by default. Choose delivery with:

| Option            | Result                                                                      |
| ----------------- | --------------------------------------------------------------------------- |
| `--delivery none` | Keep the accepted change local                                              |
| `--push`          | Push the run branch without opening a PR                                    |
| `--pr`            | Open or update a PR, address feedback and wait for CI; leave merging to you |
| `--ship`          | Follow the same review loop, then merge under the repository's policy       |

Required approval blocks `--ship`, but not `--pr`.

Local delivery pushes the checked-out branch, including existing unpushed commits. Use
`--worktree` to deliver from a separate, retained worktree on a managed branch. See
[local forge setup](../guides/forge-delivery.md#local-setup) for branch selection and recovery.

PR feedback is enabled by default. `--no-pr-feedback` disables it. See
[feedback rules](../reference/execution.md#delivery-feedback) for writer and app-bot authorization.

`auto-research` runs ten rounds by default; `options.iterations` changes the count. Results stay in
`.zeroshot/research`; `--push` publishes each accepted round. See
[research rounds and repair](../reference/execution.md#auto-research) for the full behavior.
