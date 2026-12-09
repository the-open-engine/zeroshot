---
description: 'Start a change from a GitHub, GitLab, Azure Boards, Forgejo, Jira Cloud or Linear issue and link the delivered PR or MR back to it.'
---

# Work from an issue

`--task-from` reads an issue or pull request before the run starts. A change graph such as
`software-change` uses the resulting `task` and can link its delivered PR or MR back to the issue.

```console
zeroshot run --title "PAY-412" \
  --template software-change --pr \
  --task-from https://acme.atlassian.net/browse/PAY-412 \
  --runtime-config runtime.json \
  --cwd /path/to/checkout
```

## Fields resolved from a URL

`--task-from` fills the fields declared in the graph's `initialInput`. A graph can request any combination.

| Field                           | Captured value                                                                                                                                                                              |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `url`                           | Canonical web URL confirmed by the provider.                                                                                                                                                |
| `task`                          | Quoted title, body and source URL. Jira and Linear also include authorized discussion and related issue metadata.                                                                           |
| `issueNumber`                   | Canonical issue URL. A PR omits an optional `issueNumber`. A graph requiring this field requires an issue.                                                                                  |
| `context.title`, `context.body` | Issue or PR title and description.                                                                                                                                                          |
| `context.reviewScope`           | Base and head repository, branch and commit for a PR. An issue supplies an empty record.                                                                                                    |
| `context.linkedIssues`          | Issue URL, title, body and optional `relation` for each requirement visible to the read connection.                                                                                         |
| `context.linkedIssuesStatus`    | `status` is `complete`, `partial` or `unavailable`. `reason` describes a gap. A graph requiring only the linked array requires a complete result.                                           |
| `context.discussion`            | `comments` contains `id`, `author`, `body` and `createdAt` in `oldest_first` order. `omitted` records bounded or filtered results. Forge discussion covers top-level conversation comments. |

Nested records contain only the requested fields. A graph requiring a PR's head revision needs a PR URL.
Use `--input additional.json` together with `--task-from` for other graph fields, such as
`instructions`. To include externally tracked requirements, supply `"linkedIssueUrls": [{"url": "https://acme.atlassian.net/browse/PAY-12", "connection": "roadmap"}]` in that file. The resolver reads up to 32 issues with the named connections and adds them to `context.linkedIssues` with `relation: "caller_supplied"`. The graph must declare the linked array. The completeness status describes the forge’s native links. The four resolved top-level names are reserved. With `--input` alone the CLI reads literal JSON.

| Provider                     | Issue URL path                                     | PR or MR URL path                   |
| ---------------------------- | -------------------------------------------------- | ----------------------------------- |
| GitHub and GitHub Enterprise | `/OWNER/REPO/issues/N`                             | `/OWNER/REPO/pull/N`                |
| GitLab                       | `/GROUP/PROJECT/-/issues/N` or `/-/work_items/N`   | `/GROUP/PROJECT/-/merge_requests/N` |
| Forgejo                      | `/OWNER/REPO/issues/N`                             | `/OWNER/REPO/pulls/N`               |
| Azure DevOps                 | `/PROJECT/_workitems/edit/N`                       | `/PROJECT/_git/REPO/pullrequest/N`  |
| Jira Cloud                   | `/browse/KEY` or a board link with `selectedIssue` |                                     |
| Linear                       | `/WORKSPACE/issue/KEY` with an optional title slug |                                     |

Append these paths to the HTTPS installation URL. Azure Services uses `https://dev.azure.com/ORG`.
Azure DevOps Server uses the collection, for example `https://devops.example/tfs/DefaultCollection`.
GitLab supports subgroups. Known PR tabs and comment fragments resolve to the parent resource.
Use the canonical PR link for a historical diff or iteration. The Git checkout for a text task follows
`--cwd`, `--repository` or `--workspace` independently of the issue's location.

## Read credentials

`--task-connection KEY` selects an operator-configured connection on the local or named target.
Set `RESOURCE_PROVIDER`, `RESOURCE_BASE_URL` and the credential fields in the same connection.
`RESOURCE_WEB_URL` optionally identifies a verified web alias for the canonical base, such as a
custom Jira domain. Include the Azure collection, Linear workspace or self-hosted installation prefix
and HTTPS port when applicable. The resolver checks the installation before sending credentials.

| `RESOURCE_PROVIDER`   | Named connection fields                                  | Native CLI alternative                                                                                 |
| --------------------- | -------------------------------------------------------- | ------------------------------------------------------------------------------------------------------ |
| `source.github`       | `GH_TOKEN`                                               | Host's `gh` login, or matching `GH_HOST` and `GH_TOKEN` for Cloud or `GH_ENTERPRISE_TOKEN` for Server. |
| `source.gitlab`       | `GITLAB_TOKEN`                                           | Host's `glab` login or matching `GITLAB_HOST` and `GITLAB_TOKEN`.                                      |
| `source.azure-devops` | `AZURE_DEVOPS_TOKEN`                                     | `az login` for Services, or exact `AZURE_DEVOPS_ORG` with `AZURE_DEVOPS_TOKEN` for Services or Server. |
| `source.forgejo`      | `FORGEJO_TOKEN`                                          | Matching `FORGEJO_HOST` and `FORGEJO_TOKEN`.                                                           |
| `tracker.jira`        | `JIRA_EMAIL`, `JIRA_API_TOKEN`, optional `JIRA_CLOUD_ID` | Same environment variables.                                                                            |
| `tracker.linear`      | `LINEAR_API_KEY`                                         | Same environment variable.                                                                             |

A scoped Jira token requires the `cloudId` from `https://SITE.atlassian.net/_edge/tenant_info`.
Declare Jira's canonical `RESOURCE_BASE_URL` as `https://SITE.atlassian.net` and Linear's as
`https://linear.app/WORKSPACE`. A direct Docker or Helm operator can run `zeroshot connection set`
inside the target with `ZEROSHOT_STATE_DIR` set to `RESOURCE_STORAGE/resource-connections`, where
`RESOURCE_STORAGE` is the directory passed to `target serve --storage`. The read API
uses the host's HTTPS proxy and private CA configuration. [Target connections](../concepts/targets.md)

For example, read a self-managed GitLab issue while changing a GitHub repository.

```console
GITLAB_HOST=https://gitlab.example/install zeroshot run --title "Fix checkout" \
  --template software-change --pr --target production --repository acme/web \
  --task-from https://gitlab.example/install/team/backend/-/issues/12 \
  --uniform-runtime-config runtime.json
```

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
pull request merges. A graph can also use a native issue or comment node to write directly to an authorized destination.

A target receives an issue URL only when it advertises `openengine.issue-references/v1`. Otherwise
submission, including saved-profile runs and stacks, stops before anything starts; run locally, or
give `issueNumber` a GitHub issue number or leave it empty.
