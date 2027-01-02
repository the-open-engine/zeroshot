<div align="center">

<a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot">
  <img src="docs/brand/zeroshot-lockup.png" alt="zeroshot" width="840" />
</a>

**Prompts are suggestions. Graphs are enforced.**

zeroshot is an open-source graph engine for a programmable SDLC. Define your development process as a typed directed cyclic graph where agents use judgment and the engine controls what happens next.

<p>
  <a href="https://github.com/the-open-engine/zeroshot/stargazers"><img src="https://raw.githubusercontent.com/the-open-engine/zeroshot/readme-badges/stars.svg" alt="GitHub stars" height="38" /></a>
  &nbsp;
  <a href="https://theopenengine.com/discord?from=readme"><img src="https://raw.githubusercontent.com/the-open-engine/zeroshot/readme-badges/discord.svg" alt="Join the zeroshot Discord community" height="38" /></a>
</p>

<p>
  <a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot"><img src="docs/brand/badges/website.svg" alt="zeroshot.sh" height="26" /></a>
  <a href="https://zeroshot.sh/docs/"><img src="docs/brand/badges/docs.svg" alt="Docs" height="26" /></a>
  <a href="https://www.npmjs.com/package/@the-open-engine-company/zeroshot"><img src="https://raw.githubusercontent.com/the-open-engine/zeroshot/readme-badges/npm.svg" alt="npm version" height="26" /></a>
  <a href="https://pypi.org/project/the-open-engine-zeroshot/"><img src="https://raw.githubusercontent.com/the-open-engine/zeroshot/readme-badges/pypi.svg" alt="PyPI version" height="26" /></a>
  <a href="LICENSE"><img src="docs/brand/badges/license.svg" alt="License: MIT" height="26" /></a>
</p>

</div>

```bash
npm install -g @the-open-engine-company/zeroshot
```

Ask a single coding agent to check its own work and it stops early. With zeroshot, you wire
agents, deterministic scripts, and independent reviewers into a graph that loops failures back
until every check passes. Mix Claude Code, Codex, Copilot CLI, Pi, Antigravity, OpenCode and
Hermes across steps. Local runs use your existing CLI logins and subscriptions, with no zeroshot
account and no telemetry.

## How it works

Like CI, except it starts at the issue and you define the graph. In this example, parallel
independent reviews and an adversarial test must pass before a PR opens, and any rejection or CI
failure loops back through repair.

<p align="center">
  <a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#one-graph">
    <picture>
      <source media="(prefers-reduced-motion: reduce) and (max-width: 640px)" srcset="docs/assets/example-graph-tall-light.png" />
      <source media="(prefers-reduced-motion: reduce)" srcset="docs/assets/example-graph-wide-light.png" />
      <source media="(max-width: 640px)" srcset="docs/assets/example-graph-tall-light.gif" />
      <img src="docs/assets/example-graph-wide-light.gif" alt="Animated example zeroshot graph: goal feeds a worker, acceptance review and code review run in parallel, rejections loop back through repair, and approved work passes through adversarial test, PR, CI and merge." width="840" />
    </picture>
  </a>
</p>

[Example graph JSON](docs/assets/example-graph/example-graph.graph.json) · [More examples](#full-examples)

## Benchmarks

| Benchmark                                                                                                                             | Graph                                        | Result                                                                                                                                                                                              |
| ------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **[ReviewBench](https://zeroshot.sh/blog/multi-harness-review/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot)** (219 PRs) | Parallel Claude Code + Codex reviews         | **70.7% grounded F1** (state-of-the-art on ReviewBench, ahead of closed-source tools) in **2m 42s** per PR                                                                                          |
| **[ProgramBench](https://zeroshot.sh/blog/review-loop/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot)** (20 tasks)        | Two-node build-and-check loop (GPT-5.6 Luna) | Matched GPT-5.6 Sol's single-shot score at a **median 58% of Sol's cost** and beat it on **15 of 20** tasks at equal cost, while **100 of 100** self-checking Luna sessions stopped after one build |

We dogfood zeroshot to build itself, with [autonomous PRs opened, verified, and merged in this repository](https://github.com/the-open-engine/zeroshot/pulls?q=is%3Apr+is%3Amerged+author%3Aapp%2Fzeroshot-app).

## Get started

Requires Node.js 18+ (Linux, macOS, Windows). Installs skills for Claude Code, Codex, Copilot CLI,
Pi and Antigravity. Open your agent in any repository and ask:

Zero-risk first run (parallel Claude Code + Codex PR review without editing tracked files):

```text
use zeroshot's code-review graph to review PR #42
```

Implement a change with review and repair (keeping edits local):

```text
use zeroshot to let users export their data as CSV. Keep the changes local.
```

Design a custom graph for your repository:

```text
design a zeroshot graph for this repo that checks API changes against each client
```

`software-change` defaults to PR delivery; asking to keep changes local leaves edits in your
working tree. [Installation options](docs/getting-started/install.md) · [CLI quick start](docs/getting-started/first-run.md) · [Review loop guide](docs/guides/review-loop.md)

## See it work

One Codex session versus a three-reviewer zeroshot loop building the same arctic flight game · [play both](https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#flight-demo) · [landing-page 3-way comparison](https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#design-reviewer)

<p align="center">
  <a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#flight-demo">
    <img src="docs/assets/boreal-before-after.webp" alt="Side-by-side comparison of the Boreal arctic flight game: without zeroshot (single Codex session, low-poly terrain and simple plane) versus with zeroshot (three-reviewer repair loop, glacial terrain, floatplane and full flight HUD)." width="840" />
  </a>
</p>

<a id="your-factory-is-a-json-file"></a>

## Flexibility at design time. Determinism at runtime.

Commit a [typed JSON directed cyclic graph](docs/reference/cluster/graph.md) alongside your code,
separate from the [runtime plan](docs/reference/runtime-plan.md#per-node-lanes) that binds steps to
models and tools. A graph can mix coding agents, zero-token
[scripts](docs/reference/runtime-plan.md#script), calibrated
[decision nodes](docs/reference/runtime-plan.md#decision), human
[approvals](docs/guides/ask-a-person.md), timed [waits](docs/guides/wait.md), and
[Git or issue delivery](docs/guides/forge-delivery.md) under one deterministic control plane.

- **Control over context:** reviewers start each pass in a fresh context window with only the typed
  handoff so stale diffs and tool logs never pile up, while workers can keep their conversation
  across repair passes.
- **Right model and tools per step:** mix harnesses, models, and MCP tools per node, or run shell
  [`script`](docs/reference/runtime-plan.md#script) steps with zero model calls.
- **Multi-model consensus:** run parallel models on the same judgment and route by unanimous gate
  or k-of-n quorum, so no single model's blind spot determines the outcome.
- **Static checks and SQLite recovery:** `--validate-only` rejects type mismatches and unbounded
  loops before any token is spent, and local runs checkpoint to SQLite for resume, live steering,
  and replay in `zeroshot ui`. [Execution rules](docs/concepts/execution.md) · [Observe and control](docs/guides/observe-and-control.md)

<p align="center">
  <a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#mechanisms">
    <img src="docs/assets/graph-mechanisms.png" alt="Six zeroshot graph mechanisms: map fans out a list across parallel update-and-review steps; votes routes on a 2-of-3 quorum; peers lets API and UI agents exchange messages in parallel; import nests Release, Review and Compatibility profiles; ask pauses for human approval; wait pauses until a scheduled time." width="840" />
  </a>
</p>

## Full examples

### Reproduce-first bugfix

A reproducer writes a failing test first and exits early if it cannot trigger the bug. Only
reproduced bugs reach `fix`, followed by a zero-token test `script` and unanimous `acceptance` and
`code review` before PR and CI.

<p align="center">
  <img src="docs/assets/zeroshot-workflow-bugfix.svg" alt="Reproduce-first bugfix graph: reproduce writes a failing test, a choice gate stops and asks for more information if the bug does not reproduce, otherwise fix makes the test pass, a zero-token script step runs the full test suite, acceptance and code review must both approve in parallel, and delivery opens a PR, waits for CI, and merges. Any test failure, review rejection, or CI failure loops back to fix with the failing output." width="840" />
</p>

### Web app feature

Fast `code review` and `security` diff checks guard expensive browser runs. Once both approve, the
graph boots the frontend for parallel `desktop UI`, `mobile`, and `a11y` checks, then boots the
full stack for `adversarial e2e` before PR and CI, looping any rejection back to `implement`.

<p align="center">
  <img src="docs/assets/zeroshot-workflow-webapp.svg" alt="Web app feature graph: implement feeds parallel code review and security diff checks, then booted frontend checks for desktop UI, mobile, and accessibility in parallel, then full-stack adversarial end-to-end testing, then PR, CI, and merge. Any rejection or failure loops back to implement." width="840" />
</p>

### Risky migration

After `implement`, parallel zero-token `script` steps dry-run the migration and test rollback, then
`security` and `code review` must both pass. A calibrated [decision node](docs/reference/runtime-plan.md#decision)
skips straight to PR delivery only on a high-confidence `no`, while `yes` or `uncertain` pauses at
[ask](docs/guides/ask-a-person.md) for owner sign-off.

<p align="center">
  <img src="docs/assets/zeroshot-workflow-migration.svg" alt="Risky migration graph: implement feeds parallel zero-token script steps that dry-run the migration and test rollback, then parallel security and code review that must both pass, then a calibrated decision node that skips straight to PR delivery only on a high-confidence no and otherwise pauses at a human ask owner gate before opening a PR, waiting for CI, and merging. Any script failure, review rejection, revision request, or CI failure loops back to implement." width="840" />
</p>

[More example topologies](https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#topology) · [Built-in templates](docs/concepts/execution.md#built-in-templates-are-ordinary-graphs)

## Run anywhere

| Target            | Where work runs                                                                                                                                                                                                                                      |
| ----------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Local             | In your checkout or a plain folder on your machine. [Install guide](docs/getting-started/install.md)                                                                                                                                                 |
| Self-hosted       | On your infrastructure with the [Docker target image](docker/zeroshot-target/README.md) or [Kubernetes Helm chart](charts/zeroshot-target/README.md)                                                                                                 |
| zeroshot Platform | Hosted software factory on managed machines that turns your graphs into always-on org workflows, with queues, approvals, and Slack, Teams, issue, or API triggers. [Platform docs](https://app.zeroshot.sh/docs) · [Plugins](docs/guides/plugins.md) |

Integrate with [Jira, Linear, or GitHub issues](docs/guides/issue-trackers.md), [GitHub/GitLab/Azure DevOps/Forgejo delivery](docs/guides/forge-delivery.md), [Active Memory](docs/guides/active-memory.md), the [Python SDK](sdks/python/README.md) (`pip install the-open-engine-zeroshot`), [JSON-RPC API](https://zeroshot.sh/docs/current/reference/cluster/api/), or [`zeroshot acp`](docs/guides/acp.md). [Supported providers](docs/project/harness-adapters.md) · [Network access](docs/reference/installation.md#network-access)

## Contributors

<a href="https://github.com/the-open-engine/zeroshot/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=the-open-engine/zeroshot" alt="zeroshot contributors" />
</a>

<p align="center">
  <a href="https://zeroshot.sh/world/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot">
    <picture>
      <source media="(prefers-reduced-motion: no-preference)" type="image/avif" srcset="docs/assets/zeroshot-world-replay.avif" />
      <img src="docs/assets/zeroshot-world-replay.webp" alt="Replay of the zeroshot repository history rendered with zeroshot world." width="100%" />
    </picture>
  </a>
  <br />
  <sub>Rendered with <a href="docs/world/index.md"><code>zeroshot world</code></a></sub>
</p>

## Contributing

[Development guide](CONTRIBUTING.md) · [Publishing](PUBLISHING.md) · [Security](SECURITY.md) ·
[Issues](https://github.com/the-open-engine/zeroshot/issues) · MIT ([LICENSE](LICENSE))
