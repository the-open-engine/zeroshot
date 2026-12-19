---
description: 'Run the built-in software-change graph in a local folder with Git delivery disabled. Validate the input and runtime plan before starting.'
---

# Run a first task

<p class="docs-lede">
Run the built-in <code>software-change</code> graph on a project folder. One agent makes the change,
acceptance and code review check it independently, and anything they reject goes back for repair.
This run leaves the result in your folder instead of opening a pull request.
</p>

[![The software-change graph: implementation, parallel acceptance and code review, bounded repair, optional Git delivery, and delivery repair returning to both reviews.](../assets/zeroshot-workflow.svg){ loading=lazy }](../assets/zeroshot-workflow.svg){ .docs-graph-wide }

[![The software-change graph: implementation, parallel acceptance and code review, bounded repair, optional Git delivery, and delivery repair returning to both reviews.](../assets/zeroshot-workflow-mobile.svg){ loading=lazy }](../assets/zeroshot-workflow-mobile.svg){ .docs-graph-tall }

The worker prepares documented prerequisites and candidate builds, then passes check results and
remaining gaps to both reviewers. Acceptance review checks the requested behavior; code review traces
concrete failure scenarios through affected callers. Reviews require source or execution evidence for
material defects or unmet explicit requirements. Unavailable checks, unrelated failures and optional
improvements are advisory. Required fixes return to the worker; Git delivery still enforces the
repository's required CI and merge policy.

## Before you start

- zeroshot is [installed](install.md).
- Your agent CLI is installed. Check its `--version` against the
  [supported versions](../project/harness-adapters.md).
- You are in the project folder. Git is optional; add `--cwd FOLDER` to the commands to work on
  another folder.

!!! warning "The agent edits this folder"

    Commit or back up anything you want to keep first.

## 1. Write the task

Save it as `input.json`. Replace the task with a small change that fits your project.

```json title="input.json"
{
  "task": "Add JSON output to the status command and cover it with focused tests."
}
```

The stored submission (graph, runtime settings, input and metadata) must fit within **2 MiB
(2,097,152 bytes)** of JSON. Larger submissions are refused before a run is created.
Each node's input plus its start-record bookkeeping must fit within **1 MiB (1,048,576 bytes)**.
An oversized node input fails the run at that node with a size diagnostic. These are serialized
UTF-8 byte limits, including JSON escaping. A graph may split input larger than 1 MiB into smaller
node inputs; the whole submission must still fit within 2 MiB.

## 2. Pick the agent

For OpenCode Go, use the [Go runtime example](../concepts/runtimes-and-connections.md#opencode-go).
For the CLIs below, save the matching example as `runtime.json`. Each example uses a current
model ID for that harness; replace it with any model your installed CLI and provider accept.

=== "Codex"

    ```json title="runtime.json"
    {
      "harness": "codex",
      "provider": "openai",
      "model": "gpt-6.1-sol",
      "effort": "high"
    }
    ```

=== "Claude Code"

    ```json title="runtime.json"
    {
      "harness": "claude",
      "provider": "anthropic",
      "model": "claude-sonnet-5-5",
      "effort": "high"
    }
    ```

=== "GitHub Copilot"

    ```json title="runtime.json"
    {
      "harness": "copilot",
      "provider": "github",
      "model": "auto"
    }
    ```

=== "Pi"

    ```json title="runtime.json"
    {
      "harness": "pi",
      "provider": "anthropic",
      "model": "claude-sonnet-5-5",
      "effort": "high"
    }
    ```

=== "Antigravity"

    ```json title="runtime.json"
    {
      "harness": "antigravity",
      "provider": "google",
      "model": "gemini-3.8-flash",
      "effort": "high"
    }
    ```

The local configurations above reuse your agent CLI's native login. Docker, Kubernetes and
Platform targets use provider credentials such as `OPENAI_API_KEY` from your environment or the
target's connection store. On Docker or Kubernetes you can also
[sign in with one ChatGPT account](../concepts/targets.md#direct-chatgpt) for Codex/OpenAI.
[Runtimes and connections](../concepts/runtimes-and-connections.md) explains both.
[Harness adapters](../project/harness-adapters.md) lists every agent and provider pair.

## 3. Check it

`--validate-only` checks the input, graph and runtime without starting anything. Each command here
is one line, so it pastes into Bash, PowerShell or Command Prompt.

```console
zeroshot run --title "Add JSON status output" --template software-change --delivery none --input input.json --uniform-runtime-config runtime.json --validate-only
```

It prints `{"valid":true}`, or names the input, graph or runtime problem. Connections are checked
later, when the target receives the run.

## 4. Run it

Drop `--validate-only`:

```console
zeroshot run --title "Add JSON status output" --template software-change --delivery none --input input.json --uniform-runtime-config runtime.json
```

The command streams the run as JSON lines. Ctrl-C closes the stream, not the run. From another
terminal:

```console
zeroshot list
zeroshot status RUN_ID
zeroshot logs RUN_ID
```

To follow the graph and each agent's transcript, run
[`zeroshot ui`](install.md#open-the-workspace-ui) and open the run under **Runs**.

## When it ends

A run ends when the graph reaches a terminal node, when you run `zeroshot force-stop RUN_ID`, or
when the engine or target fails. A failed foreground run exits with status 1 and prints its latest
error records, then the `zeroshot logs` command that shows the rest.
[Observe and control runs](../guides/observe-and-control.md) covers resuming a failed run.
If setup or a run fails, tell us in [Discord](https://theopenengine.com/discord).

## Next

- **Open a pull request instead.** Replace `--delivery none` with `--pr`. This needs a clean Git
  checkout with a commit, a remote and [forge access](../guides/forge-delivery.md#local-setup).
  Move `input.json` and `runtime.json` outside the checkout first, and update `--input` and
  `--uniform-runtime-config` to their new paths. Commit or stash any changes left by your first
  run, then check `git status --short` for remaining changes before starting the PR run.
- **See the graph you ran.** `zeroshot template show software-change --delivery none` prints it as
  a tree. Names marked `*` need runtime bindings. Add `--json` to export the `GraphSpec` that
  `--graph` and the Python SDK accept.
- **Go smaller.** `zeroshot template show single-worker` is one agent with no review loop.
- **Research instead of change.** Select `--template auto-research` on `zeroshot run` for a default
  limit of ten iterations. Set `options.iterations` in the input to change the limit. Results stay under
  `.zeroshot/research`; add `--push` to publish each finalized iteration.
- **Customize reviewers or add human gates.** [Build a review loop](../guides/review-loop.md) walks
  through custom reviewer instructions (for example permissions, billing or security checks) and
  cross-vendor review; [Ask a person](../guides/ask-a-person.md) pauses a graph for human approval
  or input.
