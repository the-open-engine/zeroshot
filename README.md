<div align="center">

<a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot">
  <img src="docs/brand/zeroshot-lockup.png" alt="zeroshot" width="840" />
</a>

**Prompts are suggestions. Graphs are enforced.**

zeroshot is an open-source engine for building autonomous software factories. We make zero assumptions about what your SDLC should look like.

You define it as a typed directed cyclic graph. Agents exercise judgment, and the engine deterministically enforces what happens next.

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

Ask a single coding agent to check its own work and it stops early. Zeroshot puts a deterministic
control plane around stochastic agents: define who writes a change, who reviews it in parallel
with fresh context, and where rejections loop back for repair. Mix Claude Code, Codex, Copilot
CLI, Pi, Antigravity, OpenCode and Hermes across steps. Local runs use your existing CLI logins
and subscriptions, with no zeroshot account and no telemetry.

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

### Or compose a full release graph

The same engine scales to arbitrary topologies: peer agents implementing API and UI in parallel,
a nested `Compatibility` profile fanning out across clients, a 2-of-3 cross-vendor review vote,
a zero-token migration dry-run, and conditional human approval when schema or auth changes.

<p align="center">
  <img src="docs/assets/zeroshot-workflow-release.svg" alt="Full-stack release graph: API and UI peer agents exchange messages, a nested Compatibility profile diffs schemas and maps contract tests across web, iOS, and CLI, three cross-vendor reviewers vote 2-of-3, a dry-run migration script checks safety, a choice gate asks a release owner only if schema or auth changed, and delivery opens a PR, waits for CI, and merges. Any failure loops back to repair." width="840" />
</p>

<details>
<summary>Read the same graph as text</summary>

API and UI agents implement both sides in parallel and exchange peer messages. A nested
Compatibility profile diffs schemas and maps contract tests across web, iOS, and CLI clients.
Three independent cross-vendor reviewers vote with a 2-of-3 quorum, followed by a deterministic
dry-run migration script. If schema or auth changed, a release owner approves or requests
revisions; otherwise delivery opens a PR, waits for CI, and merges. Any rejection, migration
failure, revision request, or CI failure loops back to the peer agents for repair.

</details>

[Graph JSON](docs/assets/release-factory/release-factory.graph.json) · [Runtime plan](docs/assets/release-factory/runtime.json)

### Benchmarks

| Benchmark                                                                                                                             | Graph                                | Result                                                                                                                                                                                 |
| ------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **[ReviewBench](https://zeroshot.sh/blog/multi-harness-review/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot)** (219 PRs) | Parallel Claude Code + Codex reviews | **70.7% grounded F1** (highest published entry; runners-up are closed source) in **2m 42s** per PR                                                                                     |
| **[ProgramBench](https://zeroshot.sh/blog/review-loop/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot)** (20 tasks)        | Two-node build-and-check loop        | Matched the larger model's score at a **median 58% of its cost** and beat it on **15 of 20** tasks at equal cost; **100 of 100** self-checking single sessions stopped after one build |

zeroshot runs have [opened and verified PRs in this repository](https://github.com/the-open-engine/zeroshot/pulls?q=is%3Apr+is%3Amerged+author%3Aapp%2Fzeroshot-app).

### See it work

These are just two examples where we used custom UI and design topologies to enforce quality that single agents are otherwise not capable of.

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

<a id="your-factory-is-a-json-file"></a>

## Flexibility at design time. Determinism at runtime.

A zeroshot factory is a [typed JSON directed cyclic graph](docs/reference/cluster/graph.md)
committed alongside your code, separate from the [runtime plan](docs/reference/runtime-plan.md#per-node-lanes)
that binds each node to any supported agent and model (for example, one harness writing and another reviewing:
[`review-loop.graph.json`](docs/assets/review-loop/review-loop.graph.json) ·
[`cross-vendor.runtime.json`](docs/assets/review-loop/review-loop.cross-vendor.runtime.json)). Save
both as a [profile](docs/zeroshot-cli.md#zeroshot-profile-set) to run the exact same process locally,
in CI, or on managed targets.

### Deterministic control plane

- **Static checks before tokens are spent:** `--validate-only` verifies payload types, bindings,
  unreachable branches, and loop/concurrency bounds before any agent starts. [Execution rules](docs/concepts/execution.md)
- **Verdict-driven routing:** reviewers run with fresh context and emit declared enum verdicts; a
  deterministic state reducer chooses the next node so an agent cannot talk its way past a gate.
- **Deterministic script nodes:** run tests, linters, or builds directly as [`script`](docs/reference/runtime-plan.md#script)
  steps or verifiers with zero model calls — emitting typed outputs or verdict signals without
  invoking a shell — plus workspace [setup, startup and teardown](docs/guides/runtime-environments.md).
- **Trusted delivery:** coding agents edit files without holding Git or forge credentials;
  engine-owned [delivery nodes](docs/guides/forge-delivery.md) push branches, open PRs/MRs, follow
  CI, and merge.
- **Durable state and recovery:** local runs persist to SQLite; resume failed runs from checkpoints,
  steer a live node, stream `watch`/`logs`, or replay in `zeroshot ui`. [Observe and control](docs/guides/observe-and-control.md)

### Graph mechanisms

<p align="center">
  <a href="https://zeroshot.sh/engine/?utm_source=github&utm_medium=readme&utm_campaign=zeroshot#mechanisms">
    <img src="docs/assets/graph-mechanisms.png" alt="Six zeroshot graph mechanisms: map fans out a list across parallel update-and-review steps; votes routes on a 2-of-3 quorum; peers lets API and UI agents exchange messages in parallel; import nests Release, Review and Compatibility profiles; ask pauses for human approval; wait pauses until a scheduled time." width="840" />
  </a>
</p>

| Mechanism                                                                              | What it gives you                                                                                                                                                                                                                   |
| -------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`loop`** (directed cycles)                                                           | Bounded review → reject → repair → re-review cycles with explicit retry caps                                                                                                                                                        |
| **`par`** (parallel fan-out/join)                                                      | Run independent reviewers or tracks simultaneously across harnesses or models on the same diff and join on all verdicts                                                                                                             |
| **`map`** (dynamic fan-out)                                                            | Fan out over a list of review units, packages, or files with bounded concurrency and join the results                                                                                                                               |
| **`choice` & voting**                                                                  | Deterministic branching on structured verdicts or multi-reviewer quorum                                                                                                                                                             |
| **`seq` & [profile imports](docs/reference/cluster/graph.md#profile-imports)**         | Ordered pipelines and nested subgraphs composed from saved profiles                                                                                                                                                                 |
| **[Peer networks](docs/reference/cluster/graph.md#peer-networks)**                     | Direct agent-to-agent messaging within a stage                                                                                                                                                                                      |
| **[Human approval](docs/guides/ask-a-person.md) & [waits](docs/guides/wait.md)**       | Pause a run for a person's answer or a scheduled time                                                                                                                                                                               |
| **[Delivery](docs/guides/forge-delivery.md) & [files](docs/guides/file-workflows.md)** | Keep edits local, push a branch, open or merge PRs/MRs (GitHub, GHE, GitLab, Azure DevOps, Forgejo), or emit typed files                                                                                                            |
| **[Active Memory](docs/guides/active-memory.md) & [stacks](docs/guides/stacks.md)**    | Carry lessons across runs, coordinate [plans](docs/guides/planning.md) and Platform stacked PRs, and keep [secrets](docs/concepts/runtimes-and-connections.md#runtime-configuration-contains-names-not-secret-values) out of graphs |

## Get started

The npm installer needs Node.js 18 or newer and supports Linux, macOS and Windows. It installs
skills for Claude Code, Codex, Copilot CLI, Pi and Antigravity. [Installation options](docs/getting-started/install.md)

### Review a pull request (zero-risk first run)

The built-in [`code-review`](docs/guides/code-review.md) graph is derived from our ReviewBench
graph. It splits a PR into review units, runs parallel specialist reviewers across model families
on each, and verifies every finding into one Markdown comment without editing tracked files.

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

**What if all the tests pass but a client breaks?** Suppose `GET /orders` starts including tax
in `total`. The field is still a number. A client that adds tax itself now counts it twice.

<p align="center">
  <picture>
    <source media="(max-width: 640px)" srcset="docs/assets/zeroshot-workflow-api-mobile.svg" />
    <img src="docs/assets/zeroshot-workflow-api.svg" alt="An API review and three client test suites must pass. If clients need changes or the verdict is uncertain, a person must approve. Failed checks and revision requests repeat the loop. Delivery opens a PR and waits for CI." width="840" />
  </picture>
</p>

The reviewer checks the new API behavior while `map` runs one test suite per client. Once all four
checks pass, a [decision node](docs/reference/runtime-plan.md#decision) uses the evidence to answer
“Do clients need changes?” This graph [asks a person](docs/guides/ask-a-person.md) to approve the
change if the answer is yes, the model returns a tie or the winning probability falls below the
team’s threshold. Every repair repeats all four checks.

Ask your agent to design a graph for your repository, or draft a plan with acceptance criteria first:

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
