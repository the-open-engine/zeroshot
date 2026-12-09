---
description: 'Review a pull request with the pr-review template and publish its findings as a Markdown comment. Learn what the graph checks.'
---

# Review a pull request

The `pr-review` template checks a PR's implementation and posts a concise Markdown comment.
The resolver reads GitHub, GitHub Enterprise, GitLab, Azure DevOps and Forgejo PR URLs. A custom graph
can inspect the same comparison with read credentials alone. [URL fields and credentials](issue-trackers.md)
The separate `issue-review` template retains a basic issue-proposal review; its review workflow
will be designed separately. For a deeper static review that reports every verified finding, see
[Review a PR in depth](code-review.md).

## What the graph checks

The classifier inspects the captured diff and linked requirements. It requests one reproduction
for a fix, feature, UI change, or material correctness, security, persistence, or integration risk.
It skips reproduction only for clearly small, uncritical changes such as documentation or a
mechanical refactor. Missing tools or services cannot justify skipping a required check.

When requested, the reproducer exercises the changed workflow through the full local stack.
UI changes require browser checks. It records command and browser results, including failed checks
and environment blockers, without repairing reviewed code. A missing prerequisite remains an
explicit verification gap.

The code checker then inspects the diff and its callers for correctness, lean implementation,
and clean abstraction boundaries. It checks full coverage of linked issue acceptance criteria
unless the PR or caller explicitly declares partial scope, and incorporates the reproduction
evidence into the final comment. The comment has a 150-word instruction budget: actionable
findings, a brief `Reproduction:` sentence naming the stack/browser, user action and observed
result, and a `Setup:` sentence reporting startup problems and workarounds, including resolved
ones. A skipped reproduction gives its reason. Detailed evidence stays in run history or artifacts.
The native header records the captured revisions once.

The native publisher posts the report after these agents settle. A successful run confirms
completion and publication; findings or blocked tests can still appear in its report.

## Prepare the runtime and credentials

The supplied [runtime plan](../assets/pr-review/runtime.json) assigns all three agents
`gpt-6.1-sol` at `xhigh` on Codex/OpenAI with independent execution sessions. Save it as
`runtime.json` and pass it through `--runtime-config`. The publisher is native and has no model.
Model choices remain in the caller's runtime plan rather than the graph.

The example publishes through `github.GH_TOKEN`. For another installation, bind its named connection with `RESOURCE_PROVIDER`, `RESOURCE_BASE_URL`, its credential fields, and `RESOURCE_WEB_URL` when using an alias. Publication credentials belong to the native `deliver` node. Use `--task-connection KEY` to choose the read connection independently. Direct and hosted targets advertise their supported resolution and delivery capabilities in discovery. [Resource inputs and credentials](issue-trackers.md#read-credentials)

## Run the review

Select a checkout at the PR head with no tracked changes. zeroshot refuses a mismatch instead of
switching or resetting the worktree.

```console
zeroshot run --title "Review PR 123" \
  --template pr-review \
  --task-from https://github.com/OWNER/REPOSITORY/pull/123 \
  --runtime-config runtime.json \
  --cwd /path/to/pr-checkout \
  --submission-key review-pr-123
```

For hosted execution, add `--target platform` and select a repository environment that prepares the
required stack and browser tools. Source comes from URL resolution, so a client checkout is
unnecessary. A saved PR review profile already contains its runtime and publisher; use
`--profile org:pr-review` without template or delivery overrides.

`--validate-only` prepares and validates without executing agents. Use `--input FILE` for literal JSON or combine it with `--task-from` for additional authored fields.

## Input and result

Fetching happens before the graph starts. PR intake captures `{url, context}` with title/body,
complete `context.reviewScope` base/head identities, and required `context.linkedIssues`.
Each `linkedIssues` entry has `{url, title, body}`. GitHub and GitLab expose closing relationships,
Azure exposes associated work items and Forgejo exposes dependencies. When a forge cannot enumerate
all closing links or the bounded read is incomplete, the review receives `linkedIssuesStatus` and
reports the missing requirements. A `complete` empty array means the selected identity saw no linked issues.

There is no mandatory `task` field. Optional caller `instructions` can narrow review focus or
declare partial implementation. PR comparison uses the admitted head against its merge base with
the captured base revision, including fork heads; publication refuses a changed review scope.
The graph accepts PR context; select `issue-review` with an issue URL for the separate basic path.

The built-in result retains a `receipt`; authoritative evidence is in `status.metadata.deliveryReceipt`,
with the comment permalink, identity, and body hash. Comment
publication never commits or pushes the review workspace. A custom graph can supply `{url, body}`
directly without an agent or local repository.

Retry uncertain submission with the same explicit submission key and authored configuration.
The CLI retains prepared input/source, so retries do not silently read newer discussion text.
Resume uses admitted input. One immutable comment belongs to each delivery lineage: matching
retries reuse it, while changed report content refuses with its URL. An uncertain POST reconciles
remote evidence and fails explicitly if unconfirmed; it never authorizes a blind repost.
