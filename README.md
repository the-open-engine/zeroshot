<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/zeroshot-lockup-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/brand/zeroshot-lockup-light.png" />
  <img src="docs/brand/zeroshot-lockup-light.png" alt="zeroshot" width="255" />
</picture>

**Build your own software factory, staffed by coding agents.**

[zeroshot.sh](https://zeroshot.sh/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Docs](https://zeroshot.sh/docs/) · [Research blog](https://zeroshot.sh/blog/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Platform](https://app.zeroshot.sh/docs) · [Discord](https://theopenengine.com/discord)

[![npm](https://img.shields.io/npm/v/@the-open-engine-company/zeroshot?style=flat&color=c2240c&labelColor=26221c)](https://www.npmjs.com/package/@the-open-engine-company/zeroshot) [![PyPI](https://img.shields.io/pypi/v/the-open-engine-zeroshot?style=flat&color=4a433a&labelColor=26221c)](https://pypi.org/project/the-open-engine-zeroshot/) [![license](https://img.shields.io/badge/license-MIT-4a433a?style=flat&labelColor=26221c)](LICENSE)

</div>

```bash
npm install -g @the-open-engine-company/zeroshot
```

Open source, MIT licensed, and runs locally on your Claude, ChatGPT or Copilot subscription with no
zeroshot account and no telemetry.

> **Prompts are suggestions. Graphs are enforced.**

As a coding agent's context fills up, it forgets requirements, stops questioning its own assumptions
and calls the work done, and telling it to check its work doesn't help. The agent that wrote the
code shouldn't be the one that says it works, because review has to come from a separate agent that
starts with a fresh context and the writer must not be able to ignore what it finds.

In zeroshot you define your team's process as a graph, choosing who writes, who reviews, what must
pass, where failures loop back, and which agent and model runs each step. The engine enforces the
order, the routes and the retry limits in code, so no agent can skip a step.

On 20 ProgramBench tasks with Codex CLI ([full benchmark study](https://zeroshot.sh/blog/review-loop/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot),
GPT-5.6 Luna vs GPT-5.6 Sol), a two-node zeroshot review loop outperformed single-shot sessions on
cost, score and consistency.

| Setup                                                | Measured result                                                                                  |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| Single session asked to build and check its own work | **100 of 100 sessions** stopped after one build (50.5% mean hidden-test pass rate)               |
| Small model (Luna) in a zeroshot review loop         | Reached the large model's score at a **median 58% of its cost**, winning **15 of 20** equal-cost |
| Repeatability across 5 runs per task                 | **86% of loop runs** landed within 5 points of task mean, vs 72% for Sol single shot             |

## How it works

An example factory where independent reviews, an adversarial test and CI must pass before merge. The
worker never opens the PR, because the graph does that only once every check approves.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/example-graph-wide-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/example-graph-wide-light.png" />
    <img src="docs/assets/example-graph-wide-light.png" alt="Example zeroshot graph: goal feeds a worker, acceptance review and code review run in parallel, both must approve before adversarial test, PR, CI and merge, and any rejection or failure loops back through repair." width="840" />
  </picture>
</p>

<details>
<summary>Read the same graph as text</summary>

```text
                           ┌─────────────────┐
                           │       Goal      │
                           └────────┬────────┘
                                    ▼
┌───────────────┐          ┌─────────────────┐
│     Repair    ├─────────▶┤      Worker     │
└───────┬───────┘          └────────┬────────┘
        ▲             ┌─────────────┴─────────────┐
        │             ▼                           ▼
        │  ┌─────────────────────┐     ┌─────────────────────┐
        │  │  Acceptance review  │     │     Code review     │
        │  └──────────┬──────────┘     └──────────┬──────────┘
        │             │                           │
        │             └─────────────┬─────────────┘
        ├◀─── either rejects ───────┤
        │                           │  both approve
        │                           ▼
        │                  ┌─────────────────┐
        ├◀───── fail ──────┤ Adversarial test│
        │                  └────────┬────────┘
        │                           ▼  pass
        │                        ┌─────┐     ┌─────┐        ┌───────┐
        │                        │  PR ├────▶┤  CI ├─pass──▶┤ Merge │
        │                        └─────┘     └──┬──┘        └───────┘
        └◀───────────── fail ───────────────────┘
```

</details>

See more interactive graph examples on [zeroshot.sh](https://zeroshot.sh/#one-graph).

## Workspace UI

Run `zeroshot ui` for a local browser workspace with a guided graph editor for designing profiles,
plus a Steps view and graph timeline for following live runs and replaying finished ones.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/zeroshot-ui-dark.webp" />
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/zeroshot-ui-light.webp" />
    <img src="docs/assets/zeroshot-ui-light.webp" alt="zeroshot ui showing the Steps view of a simulated API compatibility release where Round 1 fails Compatibility review, routes through repair, and passes both reviews in Round 2." width="840" />
  </picture>
</p>

## Get started

Install with the command above. It needs Node.js 18 or newer, runs on Linux, macOS and Windows, and
adds skills for Claude Code, Codex, Copilot CLI, Pi and Antigravity
([installation options](docs/getting-started/install.md)).

### Run a first task

Open your coding agent in a repo and ask for a change.

```text
use zeroshot to let users export their data as CSV. Keep the changes local.
```

This runs the built-in `software-change` graph, where one agent makes the change, acceptance review
and code review check it independently, and anything they reject goes back for repair.
`software-change` defaults to PR delivery, so "Keep the changes local" leaves the result in your
folder instead. The agent edits that folder, so commit anything you want to keep first.

Watch or replay runs in `zeroshot ui`, or follow the [CLI quick start](docs/getting-started/first-run.md)
to drive runs directly from the terminal.

### Design your own graph and plan work

To choose your own agents, models, review gates and delivery rules, ask your agent to build a graph
from your repo.

```text
design a zeroshot graph for this repo
```

Then turn a larger feature into acceptance criteria and run it.

```text
plan this with zeroshot: let users export their data as CSV
```

```text
zeroshot it
```

To edit a graph directly in JSON, follow the [review loop guide](docs/guides/review-loop.md), which
includes runnable graph, input and runtime files.

### Start from Jira, Linear or GitHub issues

Pass an issue URL with `--task-from` to pull the task before a run starts and link the delivered
pull request back to the tracker ([issue tracker guide](docs/guides/issue-trackers.md)).

```bash
zeroshot run --title "PAY-412" \
  --template software-change --pr \
  --task-from https://acme.atlassian.net/browse/PAY-412 \
  --runtime-config runtime.json \
  --cwd /path/to/checkout
```

<details>
<summary>Run from Python with the async SDK</summary>

```python
import asyncio
from zeroshot import Client, UniformRuntime


async def main() -> None:
    runtime = UniformRuntime(
        harness="codex",
        provider="openai",
        model="gpt-5.6-luna",
        effort="max",
    )
    async with Client(runtime=runtime) as client:
        result = await client.run("Add JSON output to the status command.")
    result.raise_for_failure()


asyncio.run(main())
```

Install with `pip install the-open-engine-zeroshot` ([Python SDK docs](sdks/python/README.md)).

</details>

## Built-in graphs

Run any built-in graph as is, or copy it in `zeroshot ui` as the start of your own.

| Graph             | What it does                                                                                              |
| ----------------- | --------------------------------------------------------------------------------------------------------- |
| `software-change` | Implements a task, runs acceptance and code review in parallel, repairs rejections, and delivers a PR     |
| `single-worker`   | Runs one coding agent with no review loop                                                                 |
| `pr-review`       | Checks how an existing pull request behaves and posts a concise review comment                            |
| `code-review`     | Runs specialist reviewers in depth and posts verified findings in one comment                             |
| `auto-research`   | Runs ten iterative experiment rounds by default, keeping a result only when the progress judge accepts it |

## Capabilities

### Graphs, agents and workflows

- [Graphs are JSON](docs/reference/cluster/graph.md) with work steps, judge steps, conditional
  branches, parallel fan-outs, bounded loops, maps over lists,
  [peer messaging networks](docs/reference/cluster/graph.md#peer-networks) and reusable
  [profile imports](docs/reference/cluster/graph.md#profile-imports).
- [Profiles](docs/zeroshot-cli.md#zeroshot-profile-set) save named graphs and runtime plans for
  reuse across CLI runs (`--profile`), the browser editor and Platform orgs.
- [Agent and model per node](docs/reference/runtime-plan.md#per-node-lanes) across Claude Code,
  Codex, Copilot CLI, Pi and Antigravity, plus contributed
  [OpenCode and Hermes](docs/project/harness-adapters.md) adapters, so one model family can review
  another's work on OpenAI, Anthropic, Google, OpenRouter, Bedrock, Foundry or custom endpoints.
- [Delivery and issue trackers](docs/guides/forge-delivery.md) let a run push a branch, open a PR,
  open and merge under repository rules, file or update forge issues, or leave edits in your folder,
  across GitHub, GitHub Enterprise, GitLab, contributed Forgejo and
  [Jira or Linear](docs/guides/issue-trackers.md).
- [Plans](docs/guides/planning.md) break large changes into verifiable increments, with
  [stacked PRs](docs/guides/stacks.md) of dependent runs on Platform.
- [Active Memory](docs/guides/active-memory.md) carries lessons from earlier runs into future runs
  on the same repository or graph.
- [File and folder workflows](docs/guides/file-workflows.md) run graphs on plain directories with
  typed file artifacts, outside Git repositories.

### Enforced execution

- [Static validation](docs/concepts/execution.md#the-run-boundary) rejects type mismatches,
  unbounded loops and unreachable branches before any agent starts (`--validate-only` checks without
  running).
- [Verdict-based routing](docs/concepts/execution.md#state-reduction-chooses-the-next-step) forces
  reviewers to return a verdict from a fixed set and routes on it in code, so workers cannot ignore
  a rejection.
- [Human approvals](docs/guides/ask-a-person.md) and [time-based waits](docs/guides/wait.md) pause a
  graph for a person's answer or until a scheduled time, then resume along the branch you defined.
- [Script steps](docs/reference/runtime-plan.md#script) run deterministic shell commands instead of
  an agent for checks that need zero tokens and identical answers locally.
- [Runtime environments](docs/guides/runtime-environments.md) configure setup, startup and teardown
  scripts, variables and isolated read-only context repositories before agents start.
- [Named secret connections](docs/concepts/runtimes-and-connections.md#runtime-configuration-contains-names-not-secret-values)
  keep credentials out of graphs, run history, logs and the UI.

zeroshot doesn't replace your tests, because a passing run means the checks you configured accepted
the work.

### Observe, steer and integrate

- [`zeroshot ui`](docs/guides/observe-and-control.md#browser) combines the guided graph editor with
  a readable Steps view, graph replay and node-by-node inspection.
- [CLI controls](docs/guides/observe-and-control.md#resume-event-and-log-streams) include resumable
  `watch` and `logs` streams, live `attach`, mid-run
  [`zeroshot steer`](docs/guides/observe-and-control.md#steer-a-run) targeted at a specific node,
  [pause and continue](docs/guides/observe-and-control.md#suspend-and-continue), checkpoint
  [resume](docs/guides/observe-and-control.md#restart-or-resume-a-failed-run), and a single SQLite
  [run record](docs/concepts/execution.md#durable-run-state) per local run.
- [Python SDK](sdks/python/README.md),
  [JSON-RPC WebSocket API](https://zeroshot.sh/docs/current/reference/cluster/api/)
  (`zeroshot target serve`), experimental [`zeroshot acp`](docs/guides/acp.md) to expose a saved
  local profile as an Agent Client Protocol agent, and documented
  [agent adapter](docs/project/harness-adapters.md) and
  [source-code adapter](docs/project/source-code-adapters.md) contracts.

## Where it runs

The same engine and the same graphs run locally, on your own servers, or on zeroshot Platform.

| Target            | How it runs                                                                                                                                                                                                                 | Best for                                                   |
| ----------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------- |
| Local             | Runs in any folder on your machine using your own agent subscription, with no zeroshot account ([install guide](docs/getting-started/install.md))                                                                           | Individual developers, local checkouts and non-Git folders |
| Self-hosted       | Deploy the [Docker target image](docker/zeroshot-target/README.md) or the [Kubernetes Helm chart](charts/zeroshot-target/README.md) on your own infrastructure ([targets](docs/concepts/targets.md))                        | Teams keeping runners and run storage inside their cluster |
| zeroshot Platform | Managed EU-isolated machines with org profiles, queues, Inbox approvals, `@zeroshot-app run` issue comments, ChatGPT/Codex/Claude [plugin](docs/guides/plugins.md) and one free lane ([docs](https://app.zeroshot.sh/docs)) | Shared team factories without operating infrastructure     |

Local runs keep their history on your machine and zeroshot sends no telemetry. Installation and
updates fetch releases from GitHub, and runs talk only to the model providers, Git hosts and targets
you configure ([network access](docs/reference/installation.md#network-access)).

## Community

[The Open Engine](https://theopenengine.com/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Discord](https://theopenengine.com/discord) · [X](https://x.com/OpenEngineHQ) · [LinkedIn](https://www.linkedin.com/company/the-open-engine-company/) · [Instagram](https://www.instagram.com/theopenengine/)

## Contributing

[Development guide](CONTRIBUTING.md) · [Publishing](PUBLISHING.md) · [Security](SECURITY.md) ·
[Issues](https://github.com/the-open-engine/zeroshot/issues)

MIT. See [LICENSE](LICENSE).
