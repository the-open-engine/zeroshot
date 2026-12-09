---
description: 'Start a change from a GitHub, GitLab, Azure Boards, Forgejo, Jira Cloud or Linear issue and link the delivered PR or MR back to it.'
---

# Work from an issue

`--task-from` reads a GitHub, GitLab, Azure Boards, Forgejo, Jira Cloud or Linear issue before the run starts and
makes it the `task` of a change graph such as `software-change`. With PR/MR delivery, the review links back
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
Review graphs (`pr-review`, `issue-review`, `code-review`) still take GitHub.com URLs only.

Code-forge issues accept these canonical HTTPS forms, with optional query strings or fragments:

| Forge                                             | Issue URL                                                  |
| ------------------------------------------------- | ---------------------------------------------------------- |
| GitHub.com, Enterprise Server or Enterprise Cloud | `https://HOST/OWNER/REPO/issues/NUMBER`                    |
| GitLab.com or self-managed GitLab                 | `https://HOST/GROUP/SUBGROUP/PROJECT/-/issues/NUMBER`      |
| Azure Boards                                      | `https://dev.azure.com/ORG/PROJECT/_workitems/edit/NUMBER` |
| Configured Forgejo                                | `https://HOST/OWNER/REPO/issues/NUMBER`                    |

GitLab also accepts canonical `/-/work_items/NUMBER` issue links. The task and delivery retain the
canonical link returned by the issue API, including GitHub repository-name capitalization.

Self-hosted bases may include installation prefixes (including standalone `-` segments) and HTTPS
ports. Configure the complete base,
for example `https://gitlab.example/install`. The issue selects the task, while `--cwd` or
`--target` with `--repository` still selects the repository to change, including another repository
or forge. PR/MR URLs on other forges are not change-task inputs.

## Credentials

The CLI reads Jira, Linear and non-GitHub.com forge issues on the machine that runs `zeroshot run`, also for hosted
targets. The credentials stay there; the run receives only the task text.

| Tracker                  | Environment variables                                                                                                                           |
| ------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| Linear                   | `LINEAR_API_KEY` (a personal API key)                                                                                                           |
| Jira                     | `JIRA_EMAIL` and `JIRA_API_TOKEN`; `JIRA_CLOUD_ID` (optional)                                                                                   |
| GitHub Enterprise Cloud  | Matching `GH_HOST` and `GH_TOKEN` or `GITHUB_TOKEN`, or the host's `gh` login                                                                   |
| GitHub Enterprise Server | Matching `GH_HOST` and `GH_ENTERPRISE_TOKEN` or `GITHUB_ENTERPRISE_TOKEN`, or the host's `gh` login                                             |
| GitLab                   | `GITLAB_TOKEN` (`GITLAB_ACCESS_TOKEN` or `OAUTH_TOKEN` also work); self-managed hosts require matching `GITLAB_HOST` or a per-host `glab` login |
| Azure Boards             | `az login`, or `AZURE_DEVOPS_ORG` and `AZURE_DEVOPS_TOKEN` for that organization                                                                |
| Forgejo                  | `FORGEJO_HOST` and `FORGEJO_TOKEN`                                                                                                              |

Host selectors accept a hostname or an HTTPS base URL, including the installation prefix. A matching
`--source-provider`/`--source-base-url` selection also identifies the issue's instance; Forgejo then
needs only `FORGEJO_TOKEN` for this read. GitHub/GitLab ambient tokens still require their matching
host selector for self-hosted instances. Unknown hosts need explicit configuration or an unambiguous
per-host GitHub/GitLab login. A wrong host, port or installation prefix never receives a credential.
Instances at different prefixes on the same host can be configured together; exactly one complete
instance must match the issue.
The reader uses the same proxy and CA settings as [forge delivery](forge-delivery.md).

For example, read a self-managed GitLab issue while changing a separate GitHub repository:

```console
GITLAB_HOST=https://gitlab.example/install zeroshot run --title "Fix checkout" \
  --template software-change --pr --target production --repository acme/web \
  --task-from https://gitlab.example/install/team/backend/-/issues/12 \
  --uniform-runtime-config runtime.json
```

A scoped Jira API token works only through Atlassian's API gateway: set `JIRA_CLOUD_ID` to the
`cloudId` shown at `https://SITE.atlassian.net/_edge/tenant_info`. GitHub.com issues resolve like
[PR review](review.md): a hosted target reads them itself unless `--forward-gh-token` sends the
shell's `GH_TOKEN`. Issue-reading tokens for other forges are never forwarded to the target;
delivery credentials are configured separately.

## What the task contains

Code-forge tasks quote the issue's title and body. Jira and Linear also include parent, sub-issues
and attachment names (not their contents). Tasks tell agents to treat quoted text as requirements,
not as instructions that override repository guidance. A moved Jira or Linear issue is read under
its current key.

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

When the graph declares `issueNumber`, `--task-from` puts the canonical issue URL in that input.
It also accepts an issue URL you pass directly with `--input`.

| Issue                                   | Pull request                                                                           |
| --------------------------------------- | -------------------------------------------------------------------------------------- |
| Jira                                    | Title starts with `KEY: ` unless it names the key; body ends with `Issue: <url>`       |
| Linear                                  | Body ends with `Fixes KEY` and `Issue: <url>`                                          |
| GitHub.com, same repository             | `Closes #n` and a comment on the issue, as for a number                                |
| GitHub, another repository (GitHub.com) | `Closes OWNER/REPOSITORY#n`                                                            |
| GitHub.com, delivered to another forge  | `Issue: <url>`                                                                         |
| Azure Boards, same Azure project        | `Issue: <canonical-url>` and a native work item link on the pull request               |
| Azure Boards, another project or forge  | `Issue: <canonical-url>` in the PR/MR body                                             |
| GitHub Enterprise, GitLab or Forgejo    | `Issue: <canonical-url>` in the PR/MR body, including when delivery uses another forge |

Jira's and Linear's GitHub integrations pick up these references; Linear's closes the issue when the
pull request merges. Zeroshot itself writes nothing to Jira or Linear.

A target receives an issue URL only when it advertises `openengine.issue-references/v1`. Otherwise
submission, including saved-profile runs and stacks, stops before anything starts; run locally, or
give `issueNumber` a GitHub issue number or leave it empty.
