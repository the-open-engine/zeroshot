<div align="center">

<a href="https://zeroshot.sh/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot">
  <img src="docs/brand/zeroshot-lockup.png" alt="zeroshot" width="840" />
</a>

**An open-source workflow engine for coding agents.**

[zeroshot.sh](https://zeroshot.sh/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Docs](https://zeroshot.sh/docs/) · [Research blog](https://zeroshot.sh/blog/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Platform](https://app.zeroshot.sh/docs) · [Discord](https://theopenengine.com/discord)

[![npm](https://img.shields.io/npm/v/@the-open-engine-company/zeroshot?style=flat&color=c2240c&labelColor=26221c)](https://www.npmjs.com/package/@the-open-engine-company/zeroshot) [![PyPI](https://img.shields.io/pypi/v/the-open-engine-zeroshot?style=flat&color=4a433a&labelColor=26221c)](https://pypi.org/project/the-open-engine-zeroshot/) [![license](https://img.shields.io/badge/license-MIT-4a433a?style=flat&labelColor=26221c)](LICENSE)

</div>

```bash
npm install -g @the-open-engine-company/zeroshot
```

Define who writes a change, who reviews it, and where rejected work goes for repair. Your graph
selects the agent and model for each step. Zeroshot enforces the routes and retry limits.
Local runs use your agent CLI's credentials and need no zeroshot account.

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

In a 20-task ProgramBench study with Codex CLI, GPT-5.6 Luna in a two-node review loop reached
GPT-5.6 Sol's single-session score at a median 58% of its cost. [Benchmark and methodology](https://zeroshot.sh/blog/review-loop/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot)

## Workspace UI

Run `zeroshot ui` to edit graphs, follow a live run or replay a finished one in your browser.

<p align="center">
  <img src="docs/assets/zeroshot-ui-light.webp" alt="zeroshot ui showing the Steps view of a simulated API compatibility release where Round 1 fails Compatibility review, routes through repair, and passes both reviews in Round 2." width="840" />
</p>

## Get started

The npm installer needs Node.js 18 or newer and supports Linux, macOS and Windows. It installs
skills for Claude Code, Codex, Copilot CLI, Pi and Antigravity. [Installation options](docs/getting-started/install.md)

### Run a first task

Sign in to your agent CLI, open it in your repository and ask for a change.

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

### Start from Jira, Linear or GitHub issues

`--task-from` reads an issue before the run and links the delivered PR or MR back to it. Use the
`runtime.json` from the CLI quick start. See [supported trackers, credentials and URL formats](docs/guides/issue-trackers.md).

```bash
zeroshot run --title "PAY-412" \
  --template software-change --pr \
  --task-from https://acme.atlassian.net/browse/PAY-412 \
  --uniform-runtime-config runtime.json \
  --cwd /path/to/checkout
```

From Python, install `the-open-engine-zeroshot` with pip and use the [async SDK](sdks/python/README.md).

## Built-in graphs

Run any built-in graph as is, or copy it in `zeroshot ui` as the start of your own.

| Graph             | What it does                                                                                              |
| ----------------- | --------------------------------------------------------------------------------------------------------- |
| `software-change` | Implements a task, runs acceptance and code review in parallel, repairs rejections, and delivers a PR     |
| `single-worker`   | Runs one coding agent with no review loop                                                                 |
| `pr-review`       | Checks how an existing pull request behaves and posts a concise review comment                            |
| `issue-review`    | Reviews a GitHub issue proposal and posts the report as a comment by default                              |
| `code-review`     | Runs specialist reviewers in depth and posts verified findings in one comment                             |
| `auto-research`   | Runs ten iterative experiment rounds by default, keeping a result only when the progress judge accepts it |

## Capabilities

### Graphs, agents and workflows

- Write [JSON graphs](docs/reference/cluster/graph.md) with branches, parallel reviews, bounded
  loops and maps. Agents can [message peers](docs/reference/cluster/graph.md#peer-networks).
  Save a graph and runtime as a [profile](docs/zeroshot-cli.md#zeroshot-profile-set) or
  [import another profile](docs/reference/cluster/graph.md#profile-imports).
- Assign [an agent and model per node](docs/reference/runtime-plan.md#per-node-lanes). Choose from
  Claude Code, Codex, Copilot CLI, Pi, Antigravity, OpenCode and Hermes. [Supported providers](docs/project/harness-adapters.md)
- Keep edits in your workspace, push a branch, publish or merge a PR, or create a forge issue.
  [Delivery support by forge](docs/guides/forge-delivery.md)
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

- Follow events with `watch` or `logs`, attach to an execution, steer a node or resume from a
  checkpoint. [CLI and browser controls](docs/guides/observe-and-control.md)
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
