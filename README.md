<div align="center">

<a href="https://zeroshot.sh/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot">
  <img src="docs/brand/zeroshot-lockup.png" alt="zeroshot" width="840" />
</a>

**Prompts are suggestions. Graphs are enforced.**

An open-source workflow engine for Claude Code, Codex, Copilot CLI, and other coding agents.

[zeroshot.sh](https://zeroshot.sh/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Docs](https://zeroshot.sh/docs/) · [Research blog](https://zeroshot.sh/blog/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Platform](https://app.zeroshot.sh/docs) · [Discord](https://theopenengine.com/discord)

[![GitHub stars](https://img.shields.io/github/stars/the-open-engine/zeroshot?style=flat&color=c2240c&labelColor=26221c)](https://github.com/the-open-engine/zeroshot/stargazers) [![npm](https://img.shields.io/npm/v/@the-open-engine-company/zeroshot?style=flat&color=4a433a&labelColor=26221c)](https://www.npmjs.com/package/@the-open-engine-company/zeroshot) [![PyPI](https://img.shields.io/pypi/v/the-open-engine-zeroshot?style=flat&color=4a433a&labelColor=26221c)](https://pypi.org/project/the-open-engine-zeroshot/) [![license](https://img.shields.io/badge/license-MIT-4a433a?style=flat&labelColor=26221c)](LICENSE)

</div>

```bash
npm install -g @the-open-engine-company/zeroshot
```

Ask a single coding agent to check its own work and it stops early. Zeroshot lets you define who
writes a change, who reviews it with fresh context, and where rejected work loops back for repair
— mixing Claude Code, Codex, Copilot CLI, Pi, Antigravity, OpenCode and Hermes across steps. The
engine enforces the routes and retry limits. Local runs use your existing agent CLI logins and
subscriptions, with no zeroshot account and no telemetry.

## How it works

In this custom graph, two independent reviews and an adversarial test must pass before the graph
opens a PR. CI must pass before merge.

<p align="center">
  <a href="https://zeroshot.sh/#one-graph">
    <img src="docs/assets/example-graph-wide-light.png" alt="Example zeroshot graph: goal feeds a worker, acceptance review and code review run in parallel, both must approve before adversarial test, PR, CI and merge, and any rejection or failure loops back through repair." width="840" />
  </a>
</p>

<details>
<summary>Read the same graph as text</summary>

The worker receives a goal. Acceptance review and code review run in parallel. If either rejects
the change, or the adversarial test or CI fails, the worker repairs the change and both reviews
run again.

</details>

### Benchmarks

| Benchmark                                                                                                                             | Graph                                | Result                                                                                                                                                                                 |
| ------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **[ReviewBench](https://zeroshot.sh/blog/multi-harness-review/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot)** (219 PRs) | Parallel Claude Code + Codex reviews | **70.7% grounded F1** — highest published entry (runners-up are closed source), in **2m 42s** per PR                                                                                   |
| **[ProgramBench](https://zeroshot.sh/blog/review-loop/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot)** (20 tasks)        | Two-node build-and-check loop        | Matched the larger model's score at a **median 58% of its cost** and beat it on **15 of 20** tasks at equal cost; **100 of 100** self-checking single sessions stopped after one build |

Zeroshot also builds itself: see [recent merged PRs](https://github.com/the-open-engine/zeroshot/pulls?q=is%3Apr+is%3Amerged+author%3Aapp%2Fzeroshot-app) opened and verified by zeroshot runs on this repository.

## Why graphs instead of subagents or prompt loops

- **Enforced routing, not hopeful prompting:** reviewers start with fresh context and return
  declared verdicts; the engine decides whether work loops back for repair or ships.
- **Mix agents across vendors on your existing logins:** have Codex write and Claude Code review,
  or put both on the same PR, without paying a separate API bill for local runs.
- **Checked upfront and resumable:** `--validate-only` type-checks routes and retry bounds before
  spending tokens, and failed runs resume from checkpoints without redoing finished steps.

## Get started

The npm installer needs Node.js 18 or newer and supports Linux, macOS and Windows. It installs
skills for Claude Code, Codex, Copilot CLI, Pi and Antigravity. [Installation options](docs/getting-started/install.md)

### Review a pull request (zero-risk first run)

The built-in [`code-review`](docs/guides/code-review.md) graph is derived from our ReviewBench
graph. It splits a PR into review units, runs parallel Claude Code and Codex reviewers on each,
and verifies every finding into one Markdown comment without editing tracked files.

Sign in to your agent CLI, open it in your repository and ask:

```text
use zeroshot's code-review graph to review PR #42
```

### Implement a change with review and repair

```text
use zeroshot to let users export their data as CSV. Keep the changes local.
```

`software-change` defaults to PR delivery. Asking to keep the change local leaves the reviewed
edits in your folder. Commit or back up work you want to keep before starting.

The [CLI quick start](docs/getting-started/first-run.md) shows the equivalent task and runtime files.

### Design your own graph and plan work

Ask your agent to design a graph for your repository.

```text
design a zeroshot graph for this repo
```

For a larger feature, draft acceptance criteria first. After reviewing the plan, ask the agent
to run it.

```text
plan this with zeroshot: let users export their data as CSV
```

```text
zeroshot it
```

For a hand-written graph, the [review loop guide](docs/guides/review-loop.md) includes runnable
graph, input and runtime files.

## Built-in graphs

Run any built-in graph as is, or export it as the start of your own with `zeroshot template show <name>`.

| Graph                                       | What it does                                                                                              |
| ------------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| `software-change`                           | Implements a task, runs acceptance and code review in parallel, repairs rejections, and delivers a PR     |
| `single-worker`                             | Runs one coding agent with no review loop                                                                 |
| [`code-review`](docs/guides/code-review.md) | Runs parallel specialist reviewers across model families and posts verified findings in one comment       |
| `pr-review`                                 | Checks how an existing pull request behaves and posts a concise review comment                            |
| `issue-review`                              | Reviews a GitHub issue proposal and posts the report as a comment by default                              |
| `auto-research`                             | Runs ten iterative experiment rounds by default, keeping a result only when the progress judge accepts it |

## Capabilities

### Graphs, agents and workflows

- Write [JSON graphs](docs/reference/cluster/graph.md) with branches, parallel reviews, bounded
  loops and maps. Agents can [message peers](docs/reference/cluster/graph.md#peer-networks).
  Save a graph and runtime as a [profile](docs/zeroshot-cli.md#zeroshot-profile-set) or
  [import another profile](docs/reference/cluster/graph.md#profile-imports).
- Assign [an agent and model per node](docs/reference/runtime-plan.md#per-node-lanes). Choose from
  Claude Code, Codex, Copilot CLI, Pi, Antigravity, OpenCode and Hermes. [Supported providers](docs/project/harness-adapters.md)
- Start runs from Jira, Linear or GitHub issues with `--task-from` and link delivered PRs or MRs
  back to them. [Issue trackers](docs/guides/issue-trackers.md) · [Delivery support by forge](docs/guides/forge-delivery.md)
- Use [plans](docs/guides/planning.md) and Platform [stacked PRs](docs/guides/stacks.md) for
  dependent changes. Share lessons between runs through [Active Memory](docs/guides/active-memory.md).
- [File workflows](docs/guides/file-workflows.md) use plain directories and typed file artifacts.

### Enforced execution

- Check graph types and routes with `--validate-only`. During a run, the engine routes each
  reviewer's declared verdict to its next step. [Execution rules](docs/concepts/execution.md)
- Pause for [a person's answer](docs/guides/ask-a-person.md) or
  [a scheduled time](docs/guides/wait.md). Use a [script step](docs/reference/runtime-plan.md#script)
  for checks you can express as a shell command.
- Configure [workspace setup, startup and teardown](docs/guides/runtime-environments.md).
  [Named connections](docs/concepts/runtimes-and-connections.md#runtime-configuration-contains-names-not-secret-values)
  keep credential values out of graph definitions.

### Observe, steer and integrate

- Follow events with `watch` or `logs`, attach to an execution, steer a node, resume from a
  checkpoint, or inspect and replay runs in your browser with `zeroshot ui`.
  [CLI and browser controls](docs/guides/observe-and-control.md)
- Drive runs from Python with `pip install the-open-engine-zeroshot` and the [async SDK](sdks/python/README.md).
- `zeroshot target serve` exposes the [JSON-RPC WebSocket API](https://zeroshot.sh/docs/current/reference/cluster/api/).
  Experimental [`zeroshot acp`](docs/guides/acp.md) exposes a saved local profile through Agent
  Client Protocol. [Source-code adapter contract](docs/project/source-code-adapters.md)

## Where it runs

| Target            | Where work runs                                                                                                                                                                  |
| ----------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Local             | In your checkout or a plain folder on your machine. [Install guide](docs/getting-started/install.md)                                                                             |
| Self-hosted       | On your infrastructure using the [Docker target image](docker/zeroshot-target/README.md) or [Kubernetes Helm chart](charts/zeroshot-target/README.md).                           |
| zeroshot Platform | On managed machines with organization profiles, queues and approvals. [Platform docs](https://app.zeroshot.sh/docs) · [ChatGPT, Codex and Claude plugin](docs/guides/plugins.md) |

The local CLI keeps run history on your machine and sends no telemetry. Agents and scripts use
their own tools and network settings. [Network access](docs/reference/installation.md#network-access)

## Community

[The Open Engine](https://theopenengine.com/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Discord](https://theopenengine.com/discord) · [X](https://x.com/OpenEngineHQ) · [LinkedIn](https://www.linkedin.com/company/the-open-engine-company/) · [Instagram](https://www.instagram.com/theopenengine/)

## Contributing

[Development guide](CONTRIBUTING.md) · [Publishing](PUBLISHING.md) · [Security](SECURITY.md) ·
[Issues](https://github.com/the-open-engine/zeroshot/issues)

MIT. See [LICENSE](LICENSE).
