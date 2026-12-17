---
title: Build a software factory
description: "Turn your team's development, review, testing and delivery process into a zeroshot software factory: intake, independent checks, repair loops, human gates and scheduling."
---

# Build a software factory

<p class="docs-lede">
A software factory turns your team's development and QA process into a repeatable graph. Agents
implement, review and test changes; the graph decides what runs next, how many repair passes are
allowed, and where a person has to approve before anything ships.
</p>

## The five parts of a factory

Most teams already have the rules in their heads, in `CONTRIBUTING.md`, or scattered across CI and
pull-request checklists. In zeroshot, each part maps to an enforced graph primitive:

| Stage | What it handles | Where to configure it |
| --- | --- | --- |
| **Intake** | Accepts a plain task, a structured plan, or an issue URL from GitHub, GitLab, Forgejo, Azure DevOps, Jira or Linear. | [Plan work before running it](planning.md), [Work from an issue](issue-trackers.md) |
| **Build and isolation** | Runs worker steps in an isolated checkout or container with explicit runtime, model and network boundaries. | [Targets](../concepts/targets.md), [Prepare a runtime environment](runtime-environments.md) |
| **Independent checks and repair** | Sends the workspace to separate reviewers and local script checks in parallel, returning concrete failures to the builder up to a hard retry limit. | [Build a review loop](review-loop.md), [Review a PR in depth](code-review.md) |
| **Human gates** | Pauses a branch for a decision or approval on high-risk changes, or stops at an open pull request for manual merge. | [Ask a person](ask-a-person.md), [Forge delivery](forge-delivery.md) |
| **Memory and scheduling** | Captures verified repository and workflow lessons across runs, and triggers saved profiles from cron, launchd or queues. | [Active Memory](active-memory.md), [Start runs from a scheduler](schedulers.md) |

Because the graph is separate from the [runtime plan](../concepts/runtimes-and-connections.md), you
can keep one workflow definition while changing harnesses, providers or models per node.

## Roll it out in four stages

Trying to automate an entire repository unattended on day one usually fails for the same reason: the
checks are not strict enough yet, and the tasks are too vague. Build trust incrementally.

### 1. Prove the loop locally without delivery

Start with the built-in `software-change` graph on a local folder with Git delivery disabled. Pick a
real, bounded change with clear acceptance criteria and inspect both the diff and the reviewer
diagnostics when the run finishes.

See [Run a first task](../getting-started/first-run.md).

### 2. Encode your team's actual checks

Once the default loop works on your repository, author a graph that mirrors how your team actually
reviews and tests code:

- Put deterministic checks (type checks, unit tests, integration suites, linters) in
  [script verifiers](../reference/runtime-plan.md#script) so model judgment is never used where an
  executable gives a definite answer.
- Split review by concern (for example, acceptance against the plan, code defects, and domain or
  security invariants) inside a `par` group, and route rejections back to the builder inside a
  bounded `loop`.
- Save the graph and runtime plan as a [profile](../reference/target-runtime.md#saved-profile-imports)
  so every engineer and scheduler runs the same process.

See [Build a review loop](review-loop.md) and [What a graph is made of](../concepts/graphs.md).

### 3. Deliver pull requests first

Connect the factory to GitHub, GitLab, Forgejo or Azure Repos and open pull requests while keeping
merge authority with your team. A pull request lets you measure how often reviewers catch real
defects, how often repair loops converge, and where tasks were underspecified.

If a change touches sensitive paths (such as migrations, authentication or billing), add an
[Ask a person](ask-a-person.md) node so the run pauses for explicit approval before delivery rather
than guessing.

See [Forge delivery](forge-delivery.md).

### 4. Schedule bounded work and layer memory

When a profile produces reliable pull requests on a narrow class of work (such as reproducing and
fixing well-scoped bugs, dependency updates, or backlog items with written plans):

- Validate profile updates with `--validate-only` before rolling them out to scheduled jobs.
- Submit runs asynchronously with `--detach` and a stable `--submission-key` from cron, launchd, or
  an internal queue.
- Enable [Active Memory](active-memory.md) so repo-specific fixes discovered during review reach
  future runs automatically when those files are touched.
- Use [stacks](stacks.md) when larger features split into ordered, dependent runs.

See [Start runs from a scheduler](schedulers.md).

## When a script is enough vs. when you need a graph

You do not need a graph engine for everything.

- **Use a plain script or single session** for one-off exploratory edits, throwaway prototypes, or
  mechanical codemods where a single command already verifies the result.
- **Use a zeroshot graph** when a task needs independent review that cannot be skipped by the
  builder, bounded repair loops that carry structured diagnostics between fresh sessions, parallel
  checks, human approval pauses, crash-safe resume, or a shared profile run across a team.

Model output in zeroshot cannot add an edge, skip a verifier, or raise a retry limit. Every
transition and step result is recorded in the run ledger. See
[How execution works](../concepts/execution.md).

## Practices that keep factories healthy

- **Front-load acceptance criteria.** Ambiguous tickets turn into expensive rework loops. Put
  checkable criteria and out-of-scope boundaries in the task before starting a run
  ([Plan work before running it](planning.md)).
- **Separate the builder from the checker.** Give reviewers a fresh session and distinct
  instructions so they inspect the workspace cold rather than defending earlier edits. You can also
  assign different models or providers to builder and reviewer nodes in the runtime plan.
- **Treat the factory as versioned code.** Keep graphs, runtime templates and check scripts in Git,
  test profile changes with `--validate-only`, and inspect live and finished runs with
  [Observe and control runs](observe-and-control.md) or [World](../world/index.md).

## Next

- [Run a first task](../getting-started/first-run.md) to try `software-change` locally.
- [Build a review loop](review-loop.md) for a complete, runnable graph and runtime plan.
- [Forge delivery](forge-delivery.md) to connect pull requests and merge controls.
- [Start runs from a scheduler](schedulers.md) to run saved profiles unattended.
