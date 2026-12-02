<div align="center">

# zeroshot

**Build your own software factory, staffed by coding agents.**

[zeroshot.sh](https://zeroshot.sh/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Docs](https://zeroshot.sh/docs/) · [Research blog](https://zeroshot.sh/blog/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Discord](https://theopenengine.com/discord)

[![npm](https://img.shields.io/npm/v/@the-open-engine-company/zeroshot)](https://www.npmjs.com/package/@the-open-engine-company/zeroshot)
[![license](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

</div>

```bash
npm install -g @the-open-engine-company/zeroshot
```

Open source, and it runs locally on your Claude, ChatGPT or Copilot subscription with no zeroshot
account and no telemetry.

As a coding agent's context fills up, it forgets requirements, stops questioning its own
assumptions and calls the work done, and telling it to check its work doesn't help. We asked 100
sessions to build a program and check it themselves, and all 100 stopped after one build
([see our benchmark](https://zeroshot.sh/blog/review-loop/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot)).

So the agent that wrote the code shouldn't be the one that says it works. The review has to come
from a separate agent that starts with a fresh context, and the writer must not be able to ignore
what it finds.

In zeroshot you define how your team's work gets built as a graph, so you decide who writes, who
reviews, what must pass and where failures loop back, and you pick the agent and model for each
step. The engine enforces that graph, so every task runs through it and no agent can skip a step,
which makes zeroshot a factory for software factories.

## How it works

An example factory, where independent reviews, end-to-end testing and CI must pass before merge.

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
        ├◀───── fail ──────┤ End-to-end test │
        │                  └────────┬────────┘
        │                           ▼  pass
        │                        ┌─────┐     ┌─────┐        ┌───────┐
        │                        │  PR ├────▶┤  CI ├─pass──▶┤ Merge │
        │                        └─────┘     └──┬──┘        └───────┘
        └◀───────────── fail ───────────────────┘
```

The worker never opens the PR, because the graph does that once both reviews approve and the
end-to-end test passes.

See more graph examples on [zeroshot.sh](https://zeroshot.sh/#one-graph).

## Get started

Install with the command above. It needs Node.js 18 or newer, runs on Linux, macOS and Windows,
and adds skills for Claude Code, Codex, Copilot CLI, Pi and Antigravity
([installation options](docs/getting-started/install.md)).

### Run a first task

Open your agent in a repo and ask for a change. For example:

```text
use zeroshot to let users export their data as CSV. Keep the changes local.
```

This runs the built-in `software-change` graph, where one agent makes the change, acceptance
review and code review check it independently, and anything they reject goes back for repair.
`software-change` defaults to PR delivery, so "Keep the changes local" leaves the result in your
folder instead. The agent edits that folder, so commit anything you want to keep first.

Watch the run with `zeroshot ui`, or follow the [CLI quick start](docs/getting-started/first-run.md)
to run it from the terminal.

### Design your own graph

To choose your own agents, models, review gates, and delivery, ask:

```text
design a zeroshot graph for this repo
```

The skill reads your repo and builds the graph with you. Then plan a task:

```text
plan this with zeroshot: let users export their data as CSV
```

Run the plan:

```text
zeroshot it
```

To edit a graph by hand, follow the [review loop guide](docs/guides/review-loop.md), which has
complete graph, input and runtime files.

## Features

### Graphs and agents

- **[Graphs are JSON](docs/reference/cluster/graph.md):** steps, reviewers, branches, parallel
  work, bounded loops and maps over lists. Choose [which agents can message each other](docs/reference/cluster/graph.md#peer-networks).
- **[Profiles](docs/zeroshot-cli.md#zeroshot-profile-set):** save each graph by name and pick one
  per run with `--profile`. Local graphs can [reuse a saved profile as a step](docs/reference/cluster/graph.md#profile-imports).
- **[Agent and model per node](docs/reference/runtime-plan.md#per-node-lanes):** Claude Code,
  Codex, Copilot CLI, Pi, Antigravity and others, so one vendor's model can review another's
  work. Providers are OpenAI, Anthropic, Google, OpenRouter, Bedrock, Foundry or your own
  endpoint.
- **[Delivery](docs/guides/forge-delivery.md):** a run can end by pushing a branch, opening a PR,
  or opening and merging one on GitHub, GitHub Enterprise or GitLab, or by leaving the change in
  your working copy.
- **[Plans](docs/guides/planning.md):** a plan turns a big change into small PRs, each with the
  tests it must pass. On Platform, [submit dependent changes as stacked PRs](docs/guides/stacks.md).
- **[PR review](docs/guides/review.md):** `pr-review` checks how an existing PR's change behaves,
  and [`code-review`](docs/guides/code-review.md) has specialist reviewers post their verified
  findings in one comment.
- **[Active Memory](docs/guides/active-memory.md):** agents get relevant lessons from earlier
  runs when they work on the same repo or use the same graph.

### The engine enforces them

- **[Checked before it runs](docs/concepts/execution.md#the-run-boundary):** type mismatches,
  unbounded loops and unreachable branches are rejected before any agent starts.
  `--validate-only` runs just the checks.
- **[Reviewers route the run](docs/concepts/execution.md#state-reduction-chooses-the-next-step):**
  each reviewer returns a verdict from a fixed set and the graph routes on it, so the worker
  can't ignore a rejection.
- **[Approvals](docs/guides/ask-a-person.md):** the graph can pause for your answer before a
  step, then follow the branch you defined.
- **[Script steps](docs/reference/runtime-plan.md#script):** a step can be a command instead of
  an agent, so that check gives the same answer every time and uses no tokens. Local runs only.
- **[Secrets stay out of the record](docs/concepts/runtimes-and-connections.md#runtime-configuration-contains-names-not-secret-values):**
  credentials are stored once as named connections and kept out of graphs, run history, logs and
  the UI.

zeroshot doesn't replace your tests, because a passing run means the checks you configured
accepted the work.

### Observe and steer a run

- **[`zeroshot ui`](docs/guides/observe-and-control.md#browser):** each node's input, output and
  logs in the browser, on a timeline you can replay.
- **[CLI](docs/guides/observe-and-control.md#resume-event-and-log-streams):** `watch` and `logs`
  stream resumable events, and `attach` follows a running agent.
- **[Steering](docs/guides/observe-and-control.md#steer-a-run):** redirect a running agent with
  `zeroshot steer RUN_ID --node tester "Check Windows too"`.
- **[Run record](docs/concepts/execution.md#durable-run-state):** each local run keeps its
  history in one SQLite file.
- **[Resume](docs/guides/observe-and-control.md#restart-or-resume-a-failed-run):** restart a failed
  run from a checkpoint without redoing finished steps.
- **[Pause](docs/guides/observe-and-control.md#suspend-and-continue):** stop a run at its next
  checkpoint and continue it later.

### Build on it

- **[Python SDK](sdks/python/README.md):** async Python client for submitting, watching and
  waiting on runs.
- **[JSON-RPC API](https://zeroshot.sh/docs/current/reference/cluster/api/):** run
  `zeroshot target serve` and connect over WebSocket to submit runs, watch their status and which
  nodes are running, and stream logs.
- **[Agent adapters](docs/project/harness-adapters.md):** the supported agents, and a documented
  contract for adding another.

## Hosting

Run locally, [self-host with Docker](docker/zeroshot-target/README.md), or use
[zeroshot Platform](https://app.zeroshot.sh/docs), where your organization shares its graphs and
a run queue and runs use your own model API keys. From ChatGPT, Codex or Claude, the
[plugin](docs/guides/plugins.md) runs graphs on Platform without the CLI.

Local runs keep their history on your machine. zeroshot sends no telemetry. Installation and
updates fetch releases from GitHub. Runs use the model providers, Git hosts and targets you
configure. See [network access](docs/reference/installation.md#network-access).

## Community

[The Open Engine](https://theopenengine.com/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot) · [Discord](https://theopenengine.com/discord) · [X](https://x.com/OpenEngineHQ) · [LinkedIn](https://www.linkedin.com/company/the-open-engine-company/) · [Instagram](https://www.instagram.com/theopenengine/)

## Contributing

[Development guide](CONTRIBUTING.md) · [Publishing](PUBLISHING.md) · [Security](SECURITY.md) ·
[Issues](https://github.com/the-open-engine/zeroshot/issues)

MIT. See [LICENSE](LICENSE).
