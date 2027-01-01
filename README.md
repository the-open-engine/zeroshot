<div align="center">

<a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot">
  <img src="docs/brand/zeroshot-lockup.png" alt="zeroshot" width="840" />
</a>

**Prompts are suggestions. Graphs are enforced.**

zeroshot is an open-source engine for building autonomous software factories. Define your SDLC as a typed directed cyclic graph where agents use judgment and the engine manages the flow.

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

Ask a single coding agent to check its own work and it stops early. With zeroshot, you define who
makes the change, who reviews it in parallel with fresh context, and where rejected changes loop
back for fixes. Mix Claude Code, Codex, Copilot CLI, Pi, Antigravity, OpenCode and Hermes across
steps. Local runs use your existing CLI logins and subscriptions, with no zeroshot account and no
telemetry.

## How it works

Like CI, except it starts at the issue. In this custom graph, parallel independent reviews and an
adversarial test must pass before a PR opens, and any rejection or CI failure loops back through
repair.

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

<details>
<summary>Read the same graph as text</summary>

The worker receives a goal. Acceptance review and code review run in parallel. If either rejects
the change, or the adversarial test or CI fails, the worker repairs the change and both reviews
run again.

</details>

[Graph JSON](docs/assets/example-graph/example-graph.graph.json) · [Runtime plan](docs/assets/example-graph/runtime.json)

## Benchmarks

| Benchmark                                                                                                                             | Graph                                        | Result                                                                                                                                                                                              |
| ------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **[ReviewBench](https://zeroshot.sh/blog/multi-harness-review/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot)** (219 PRs) | Parallel Claude Code + Codex reviews         | **70.7% grounded F1** (highest published entry; runners-up are closed source) in **2m 42s** per PR                                                                                                  |
| **[ProgramBench](https://zeroshot.sh/blog/review-loop/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot)** (20 tasks)        | Two-node build-and-check loop (GPT-5.6 Luna) | Matched GPT-5.6 Sol's single-shot score at a **median 58% of Sol's cost** and beat it on **15 of 20** tasks at equal cost, while **100 of 100** self-checking Luna sessions stopped after one build |

zeroshot runs have [opened and verified PRs in this repository](https://github.com/the-open-engine/zeroshot/pulls?q=is%3Apr+is%3Amerged+author%3Aapp%2Fzeroshot-app).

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

Open Claude Code, Codex, or another supported agent in your repository and have it design a graph
for your workflow, or write a plan with acceptance criteria first.

```text
design a zeroshot graph for this repo that checks API changes against each client
```

```text
plan this with zeroshot: let users export their data as CSV
```

```text
zeroshot it
```

For a hand-written graph, follow the [review loop guide](docs/guides/review-loop.md).

## See it work

Side-by-side runs comparing a single agent session against custom zeroshot topologies, from visual
design loops to iterative performance research.

Same README, three runs on Claude Code (Opus 5.5) · [try it live](https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#design-reviewer)

<p align="center">
  <a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#design-reviewer">
    <img src="docs/assets/landing-page-before-after.webp" alt="Three-way comparison of a landing page built from the same README by Claude Code on Opus 5.5: Claude Code alone (one session, dense copy, truncated install command and stacked buttons), Claude Code with the design rules in the prompt (cleaner layout, demo still below the fold), and with zeroshot's design reviewer repair loop (editorial typography, complete install command, and the illustrative run trace above the fold)." width="840" />
  </a>
</p>

Same arctic flight game on Codex (`functionality`, `visual`, `integrity` reviewers) · [play both](https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#flight-demo)

<p align="center">
  <a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#flight-demo">
    <img src="docs/assets/boreal-before-after.webp" alt="Side-by-side comparison of the Boreal arctic flight game: without zeroshot (single Codex session, low-poly terrain and simple plane) versus with zeroshot (three-reviewer repair loop, glacial terrain, floatplane and full flight HUD)." width="840" />
  </a>
</p>

Beyond pull requests, the built-in `auto-research` graph runs 10 iterative experiment rounds by
default, pairing three independent scouts and a researcher with a fresh read-only reviewer whose
verdict controls whether each round is accepted or sent back for correction. In one run, 10
iterations made an exact geometry computation **21.1× faster** on CPU. [Watch the 20-second run](https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#not-just-coding) · [Explore more topologies](https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#topology) (security audit, trading algorithm, reproduce-first bugfix, and more)

<a id="your-factory-is-a-json-file"></a>

## Flexibility at design time. Determinism at runtime.

A zeroshot factory is a [typed JSON directed cyclic graph](docs/reference/cluster/graph.md)
committed alongside your code, separate from the [runtime plan](docs/reference/runtime-plan.md#per-node-lanes)
that binds each node to an agent and model (for example, Codex writing and Claude Code reviewing:
[`review-loop.graph.json`](docs/assets/review-loop/review-loop.graph.json) ·
[`cross-vendor.runtime.json`](docs/assets/review-loop/review-loop.cross-vendor.runtime.json)). Save
both as a [profile](docs/zeroshot-cli.md#zeroshot-profile-set) to run the exact same process locally,
in CI, or on managed targets.

### Why graphs beat one long session

- **No context rot:** nodes using `sessionScope: execution` (the default for reviewers) start each
  visit in a fresh context window with only the typed handoff from previous steps, so stale diffs
  and tool logs do not pile up, while nodes using `sessionScope: node_instance` (such as workers
  during repairs) keep their own conversation across passes.
- **Right model and tools for each step:** break work into focused nodes so each step runs with the
  agent, model, and tools suited to that task instead of asking a single generalist session to do
  everything.
- **Multi-model consensus:** run parallel models on the same judgment and route by unanimous gate
  for hard checks or k-of-n quorum for noisy calls, so no single model's blind spot determines the
  outcome.
- **Static checks before tokens are spent:** `--validate-only` verifies payload types, bindings,
  unreachable branches, and loop/concurrency bounds before any agent starts. [Execution rules](docs/concepts/execution.md)
- **Verdict-driven routing and script steps:** reviewers emit declared enum verdicts routed by a
  deterministic state reducer, and shell [`script`](docs/reference/runtime-plan.md#script) steps
  run tests, linters, or migrations with zero model calls, plus workspace [setup, startup and teardown](docs/guides/runtime-environments.md).
- **Durable state and recovery:** local runs persist to SQLite, so you can resume failed runs from
  checkpoints, steer a live node, stream `watch`/`logs`, or replay in `zeroshot ui`. [Observe and control](docs/guides/observe-and-control.md)

### Graph mechanisms

<p align="center">
  <a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#mechanisms">
    <img src="docs/assets/graph-mechanisms.png" alt="Six zeroshot graph mechanisms: map fans out a list across parallel update-and-review steps; votes routes on a 2-of-3 quorum; peers lets API and UI agents exchange messages in parallel; import nests Release, Review and Compatibility profiles; ask pauses for human approval; wait pauses until a scheduled time." width="840" />
  </a>
</p>

| Mechanism                                                                              | What it gives you                                                                                                                                                                                                                   |
| -------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`loop`** (directed cycles)                                                           | Bounded review → reject → repair → re-review cycles with explicit retry caps                                                                                                                                                        |
| **`par`** (parallel fan-out/join)                                                      | Run independent reviewers or tracks simultaneously (e.g. Claude Code + Codex on the same diff) and join on all verdicts                                                                                                             |
| **`map`** (dynamic fan-out)                                                            | Fan out over a list of review units, packages, or files with bounded concurrency and join the results                                                                                                                               |
| **`choice` & voting**                                                                  | Deterministic branching on structured verdicts or multi-reviewer quorum                                                                                                                                                             |
| **`seq` & [profile imports](docs/reference/cluster/graph.md#profile-imports)**         | Ordered pipelines and nested subgraphs composed from saved profiles                                                                                                                                                                 |
| **[Peer networks](docs/reference/cluster/graph.md#peer-networks)**                     | Direct agent-to-agent messaging within a stage                                                                                                                                                                                      |
| **[Human approval](docs/guides/ask-a-person.md) & [waits](docs/guides/wait.md)**       | Pause a run for a person's answer or a scheduled time                                                                                                                                                                               |
| **[Delivery](docs/guides/forge-delivery.md) & [files](docs/guides/file-workflows.md)** | Keep edits local, push a branch, open or merge PRs/MRs (GitHub, GHE, GitLab, Azure DevOps, Forgejo), or emit typed files                                                                                                            |
| **[Active Memory](docs/guides/active-memory.md) & [stacks](docs/guides/stacks.md)**    | Carry lessons across runs, coordinate [plans](docs/guides/planning.md) and Platform stacked PRs, and keep [secrets](docs/concepts/runtimes-and-connections.md#runtime-configuration-contains-names-not-secret-values) out of graphs |

## A few examples

Three software development graphs built from the same mechanisms to enforce different gates.

### Reproduce-first bugfix

A reproducer writes a failing test on current code first. If it cannot reproduce the bug, a choice
branch stops the run and asks for more information before any application code changes. Otherwise,
`fix` makes the test pass, a zero-token `script` step runs the full test suite, and `acceptance`
and `code review` must both approve before PR delivery and CI. Any failure loops back to `fix`
with the failing output.

<p align="center">
  <img src="docs/assets/zeroshot-workflow-bugfix.svg" alt="Reproduce-first bugfix graph: reproduce writes a failing test, a choice gate stops and asks for more information if the bug does not reproduce, otherwise fix makes the test pass, a zero-token script step runs the full test suite, acceptance and code review must both approve in parallel, and delivery opens a PR, waits for CI, and merges. Any test failure, review rejection, or CI failure loops back to fix with the failing output." width="840" />
</p>

<details>
<summary>Read the same graph as text</summary>

The reproducer reads the issue and writes a failing test on the current code. If it cannot trigger
the bug, a choice branch stops the run and asks for more information without editing application
code. If it reproduces, the fix node makes the test pass, a deterministic zero-token script step
runs the full test suite, and acceptance and code review run in parallel with unanimous approval
required before opening a PR, waiting for CI, and merging. Any test failure, review rejection, or
CI failure loops back to fix with the failing output.

</details>

### Web app feature

Protect expensive browser sessions with cheap diff checks first. Once `implement` finishes,
`code review` and `security` check the diff in parallel. When both pass, the graph boots the
frontend for parallel desktop UI, mobile, and accessibility checks, then boots the full stack for
adversarial end-to-end testing before opening a PR and waiting for CI. Any rejection or failure
loops back to `implement`.

<p align="center">
  <img src="docs/assets/zeroshot-workflow-webapp.svg" alt="Web app feature graph: implement feeds parallel code review and security diff checks, then booted frontend checks for desktop UI, mobile, and accessibility in parallel, then full-stack adversarial end-to-end testing, then PR, CI, and merge. Any rejection or failure loops back to implement." width="840" />
</p>

<details>
<summary>Read the same graph as text</summary>

The implement step writes the change. Code review and security check the diff in parallel first so
cheap checks catch problems before any browser starts. When both approve, the graph boots the
frontend and runs desktop UI, mobile, and accessibility checks in parallel. Next, an adversarial
end-to-end verifier boots the full stack before delivery opens a PR, waits for CI, and merges. Any
rejection or CI failure loops back to implement.

</details>

### Risky migration

For schema or auth changes you do not want blindly auto-merged, parallel zero-token `script` steps
dry-run the migration and test rollback right after `implement`, then `security` and `code review`
must both approve. Next, a calibrated [decision node](docs/reference/runtime-plan.md#decision) uses
the evidence to judge whether the change needs human sign-off. Only a high-confidence `no` skips
straight to PR delivery; `yes`, a tie, or anything below the team's probability threshold pauses at
an [ask](docs/guides/ask-a-person.md) node for an owner to approve or request revisions. Any script
failure, review rejection, revision request, or CI failure loops back to `implement`.

<p align="center">
  <img src="docs/assets/zeroshot-workflow-migration.svg" alt="Risky migration graph: implement feeds parallel zero-token script steps that dry-run the migration and test rollback, then parallel security and code review that must both pass, then a calibrated decision node that skips straight to PR delivery only on a high-confidence no and otherwise pauses at a human ask owner gate before opening a PR, waiting for CI, and merging. Any script failure, review rejection, revision request, or CI failure loops back to implement." width="840" />
</p>

<details>
<summary>Read the same graph as text</summary>

The implement step writes the schema or auth change. Parallel zero-token script steps dry-run the
migration and test rollback. Once both pass, security and code review run in parallel with
unanimous approval required. A calibrated decision node then evaluates whether the change needs
owner sign-off: if the answer is no above the team's probability threshold, delivery opens a PR
directly; if the answer is yes or uncertain, an ask node pauses for an owner to approve or request
revisions before opening a PR, waiting for CI, and merging. Any script failure, review rejection,
revision request, or CI failure loops back to implement.

</details>

[More example topologies](https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#topology) · [Full release graph JSON](docs/assets/release-factory/release-factory.graph.json)

## Built-in graphs

Run any built-in graph as is, or export its JSON as the start of your own with `zeroshot template show <name> --json`.

| Graph                                       | What it does                                                                                                                                                                                                                        |
| ------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `software-change`                           | Implements a task, runs acceptance and code review in parallel, repairs rejections, and delivers a PR                                                                                                                               |
| [`code-review`](docs/guides/code-review.md) | Runs parallel specialist reviewers across model families and posts verified findings in one comment                                                                                                                                 |
| `pr-review`                                 | Checks how an existing pull request behaves and posts a concise review comment                                                                                                                                                      |
| `issue-review`                              | Reviews a GitHub issue proposal and posts the report as a comment by default                                                                                                                                                        |
| `auto-research`                             | Runs ten iterative experiment rounds by default, keeping a result only when the progress judge accepts it ([21.1× CPU demo](https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#not-just-coding)) |
| `single-worker`                             | Runs one coding agent with no review loop                                                                                                                                                                                           |

## Integrate and deploy

- **Issue trackers:** start runs from Jira, Linear or GitHub issues with `--task-from` and link delivered PRs or MRs back to them. [Issue trackers](docs/guides/issue-trackers.md)
- **Harnesses:** Claude Code, Codex, Copilot CLI, Pi, Antigravity, OpenCode and Hermes. [Supported providers](docs/project/harness-adapters.md) · [Source-code adapter contract](docs/project/source-code-adapters.md)
- **SDK and APIs:** drive runs from Python (`pip install the-open-engine-zeroshot`, [async SDK](sdks/python/README.md)), connect over WebSocket with `zeroshot target serve` ([JSON-RPC API](https://zeroshot.sh/docs/current/reference/cluster/api/)), or expose a saved profile through experimental [`zeroshot acp`](docs/guides/acp.md).

| Target            | Where work runs                                                                                                                                                                                                                                                                |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Local             | In your checkout or a plain folder on your machine. [Install guide](docs/getting-started/install.md)                                                                                                                                                                           |
| Self-hosted       | On your infrastructure using the [Docker target image](docker/zeroshot-target/README.md) or [Kubernetes Helm chart](charts/zeroshot-target/README.md).                                                                                                                         |
| zeroshot Platform | On managed machines with organization profiles, queues and approvals. Runs start on a schedule, from new issues and pull requests, or from Slack, Teams or the API. [Platform docs](https://app.zeroshot.sh/docs) · [ChatGPT, Codex and Claude plugin](docs/guides/plugins.md) |

The local CLI keeps run history on your machine and sends no telemetry. Agents and scripts use
their own tools and network settings. [Network access](docs/reference/installation.md#network-access)

## Contributors

<a href="https://github.com/the-open-engine/zeroshot/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=the-open-engine/zeroshot" alt="zeroshot contributors" />
</a>

<p align="center">
  <a href="https://zeroshot.sh/world/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot">
    <picture>
      <source media="(prefers-reduced-motion: no-preference)" type="image/avif" srcset="docs/assets/zeroshot-world-replay.avif" />
      <img src="docs/assets/zeroshot-world-replay.webp" alt="Blueprint replay of the zeroshot repository history rendered with zeroshot world." width="100%" />
    </picture>
  </a>
  <br />
  <sub>Rendered with <a href="docs/world/index.md"><code>zeroshot world</code></a></sub>
</p>

## Contributing

[Development guide](CONTRIBUTING.md) · [Publishing](PUBLISHING.md) · [Security](SECURITY.md) ·
[Issues](https://github.com/the-open-engine/zeroshot/issues)

MIT. See [LICENSE](LICENSE).
