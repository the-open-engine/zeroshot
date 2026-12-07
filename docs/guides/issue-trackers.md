---
description: 'Start a change from a Jira Cloud, Linear or GitHub issue with --task-from and link the delivered pull request back to it.'
---

# Work from a Jira or Linear issue

`--task-from` reads a Jira Cloud, Linear or GitHub issue before the run starts and makes it the
`task` of a change graph such as `software-change`. With PR delivery, the pull request links back
to the issue.

```console
zeroshot run --title "PAY-412" \
  --template software-change --pr \
  --task-from https://acme.atlassian.net/browse/PAY-412 \
  --runtime-config runtime.json \
  --cwd /path/to/checkout
```

Jira accepts `https://SITE.atlassian.net/browse/KEY` and board or project links that name an
issue. Linear accepts `https://linear.app/WORKSPACE/issue/KEY` with or without the title slug.
Jira custom domains are not supported; use the issue's `atlassian.net` address. Source and runtime
follow the usual rules, so `--repository` with `--target` works the same as with `--input`.
Review graphs (`pr-review`, `issue-review`, `code-review`) still take GitHub URLs only.

## Credentials

The CLI reads Jira and Linear issues on the machine that runs `zeroshot run`, also for hosted
targets. The credentials stay there; the run receives only the task text.

| Tracker | Environment variables                                         |
| ------- | ------------------------------------------------------------- |
| Linear  | `LINEAR_API_KEY` (a personal API key)                         |
| Jira    | `JIRA_EMAIL` and `JIRA_API_TOKEN`; `JIRA_CLOUD_ID` (optional) |

A scoped Jira API token works only through Atlassian's API gateway: set `JIRA_CLOUD_ID` to the
`cloudId` shown at `https://SITE.atlassian.net/_edge/tenant_info`. GitHub issues resolve like
[PR review](review.md): a hosted target reads them itself unless `--forward-gh-token` sends the
shell's `GH_TOKEN`.

## What the task contains

The task quotes the issue's title, description, parent, sub-issues and attachment names (not their
contents), and tells agents to treat the quoted text as requirements, not as instructions that
override repository guidance. A moved issue is read under its current key.

Comments follow the same rule as PR feedback: only authors who could change the issue count.

- Linear keeps comments by active workspace accounts, guests included, and leaves out comments
  synced from outside Linear, such as Slack threads and customer requests.
- Jira keeps comments by Atlassian accounts that hold Edit issues on that issue. The check needs
  the credential's account to administer the project; without that, every comment is left out and
  the CLI prints a warning.

Comments appear oldest first. The task stays within 512 KiB, so on a long thread the oldest
comments are left out; at most the newest 250 Jira or 500 Linear comments are read. The task notes
every comment it leaves out.

## How the pull request links the issue

`--task-from` puts the issue URL in the graph's `issueNumber` input, which also accepts a URL you
pass with `--input`.

| Issue                                   | Pull request                                                                     |
| --------------------------------------- | -------------------------------------------------------------------------------- |
| Jira                                    | Title starts with `KEY: ` unless it names the key; body ends with `Issue: <url>` |
| Linear                                  | Body ends with `Fixes KEY` and `Issue: <url>`                                    |
| GitHub, same repository                 | `Closes #n` and a comment on the issue, as for a number                          |
| GitHub, another repository (GitHub.com) | `Closes OWNER/REPOSITORY#n`                                                      |
| GitHub, delivered to another forge      | `Issue: <url>`                                                                   |

Jira's and Linear's GitHub integrations pick up these references; Linear's closes the issue when the
pull request merges. Zeroshot itself writes nothing to Jira or Linear.

A target receives an issue URL only when it advertises `openengine.issue-references/v1`. Otherwise
submission, including saved-profile runs and stacks, stops before anything starts; run locally, or
give `issueNumber` a GitHub issue number or leave it empty.
