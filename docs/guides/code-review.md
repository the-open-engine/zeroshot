---
description: 'Review a pull request in depth with the code-review template: parallel specialist reviewers, verified findings, and one Markdown comment.'
---

# Review a PR in depth

The `code-review` template reviews a pull request with parallel specialist reviewers, verifies
their findings, and posts them as one Markdown comment. It takes the same input as
[`pr-review`](review.md) and publishes through the same comment delivery. `pr-review` reproduces
the changed behavior through the full local stack and posts a short verdict. `code-review` reads
the change and reports every verified finding with its location, severity and suggested fix.
It does not install dependencies or start applications, services or browsers.

Use `--template code-review-focused` with the same runtime to limit the report to concrete bugs,
regressions and severe inefficiencies. It covers uncommon failure paths and omits standalone
suggestions about style, maintainability or test coverage. Both templates check whether common
user modes can bypass a claimed performance improvement.

## What the graph does

```text
triage                 summary and instructions to form at most six review units
discover (parallel)
  per unit:            two broad reviews, a design review
  whole change:        contracts, claims
finalize (parallel)
  per unit:            merge, try to disprove and rewrite the unit's findings
  remaining files:     the same for findings outside every unit
report                 final findings → one Markdown comment
deliver                native comment publication
```

Triage summarizes the change and splits its files into review units of a size one reviewer can
examine carefully, keeping files that must be read together in the same unit. Three reviewers then
examine every unit: two independent broad reviews and a design review that compares the code with
the rest of the codebase. At the same time, two reviewers each hunt one kind of failure across the
whole change: broken contracts between the changed code and its callers, and claims in the PR,
documentation and tests that disagree with the code. The claims reviewer also checks every
acceptance criterion in the linked issues, unless the PR or the caller declares a partial
implementation.

For every unit, a finalizer merges duplicate findings for the unit's files, tries to disprove each
one against the real callers, guards and configuration, and rewrites the survivors with exact line
ranges. Another finalizer does the same for findings outside every unit.

The report opens with the total finding count. Standard reviews group findings under High,
Medium and Low. Focused reviews use Critical, High and Medium.
Each section shows its count. Each finding names the defect, links to the reviewed lines when
possible, and explains the impact and suggested fix. The report omits empty sections.
When there are no findings, it still posts a short confirmation. The publisher adds the PR URL
and the reviewed revisions.

The graph instructs agents to inspect the checkout and the diff of the admitted head against its
merge base with the captured base revision, without changing tracked files. A change with N units
runs 4N + 5 agent executions before retries. A crashed agent is retried once. Any other agent failure
stops the run before publication. Each map processes at most eight review units concurrently.
Finding problems is a successful review.

A confirmed native usage quota refusal bypasses crash retries. Its failure context preserves
reset information and guidance to [resume after usage becomes available](observe-and-control.md#restart-or-resume-a-failed-run).
Codex confirms quota only from terminal app-server `usageLimitExceeded`; see the
[native failure signals](../reference/cluster/graph.md).

## Prepare the runtime and credentials

The supplied [runtime plan](../assets/code-review/runtime.json) splits the agents across Claude
Code and Codex, so that each unit is reviewed by both model families. Save it
as `runtime.json` and pass it through `--runtime-config`. It needs a Claude Code and a Codex login.
Model choices remain in the caller's runtime plan rather than the graph, so a plan with other
models, or a uniform runtime through `--uniform-runtime-config`, works as well.

The supplied plan sets `workspaceCheckpoints: false` for local reviews, skipping file snapshots
and the Restic dependency. History, structured outputs, logs and comment receipts remain durable.
A failed run can restart against its retained checkout, but cannot resume from a workspace snapshot.
Set the same field in a uniform runtime file to use this policy with `--uniform-runtime-config`.

The supplied plan also turns off [Active Memory](active-memory.md): reviews neither read nor
collect lessons, and no postmortem runs after the review. Remove the `activeMemory` and
`globalAgents` sections from your copy to use the defaults again.

The example publishes with the `github` connection's `GH_TOKEN`. For another installation, bind its named connection and credential fields on the native `deliver` node. Use `--task-connection` to select the reader independently. [Connection fields](issue-trackers.md#read-credentials)

## Run the review

Select a checkout at the PR head with no tracked changes. zeroshot refuses a mismatch instead of
switching or resetting the worktree.

```console
zeroshot run --title "Code review PR 123" \
  --template code-review \
  --task-from https://github.com/OWNER/REPOSITORY/pull/123 \
  --runtime-config runtime.json \
  --cwd /path/to/pr-checkout \
  --submission-key code-review-pr-123
```

`--validate-only` prepares and validates without executing agents. For hosted execution, add
`--target platform`. Keeping `workspaceCheckpoints: false` requires a compatible CLI and a target
advertising [checkpoint opt-out](../reference/target-runtime.md#hosted-workspace-checkpoint-opt-out).
For other targets, set the field to `true` or remove it. Source comes from URL resolution, so a client
checkout is unnecessary. Legacy template catalogs keep checkpoints enabled; supporting hosts may
explicitly preserve the supplied opt-out default.

## Input and result

The input and result match [`pr-review`](review.md#input-and-result). `--task-from` captures
`{url, context}` with the PR title and body, the complete `context.reviewScope`, and the visible linked issues. `linkedIssuesStatus` records a partial or unavailable native link set. Optional caller `instructions` can narrow the review or declare a partial implementation.
Like `pr-review`, the template requires comment delivery. The result retains the comment
`receipt`, and each agent's findings stay in run history.

With prepared JSON passed through `--input`, the local checkout's upstream must name the captured
PR base branch, for example `origin/main`. `--task-from` supplies that source identity itself.
