---
description: 'Set up GitHub, GitLab, Azure DevOps and Forgejo delivery with native CLI logins or token connections.'
---

# Forge delivery

GitHub, GitLab, Forgejo and Azure Repos use the same delivery nodes for pull requests, merge checks and conversation comments. Issue nodes also work with Azure Boards work items, Jira Cloud projects and Linear teams.

| Service                                     | Minimum version   | API credential       |
| ------------------------------------------- | ----------------- | -------------------- |
| GitHub.com / Enterprise Cloud (`*.ghe.com`) | Hosted service    | `GH_TOKEN`           |
| GitHub Enterprise Server                    | 3.22.2            | `GH_TOKEN`           |
| GitLab.com / self-managed GitLab            | 19.5.1            | `GITLAB_TOKEN`       |
| Azure DevOps Services                       | Hosted service    | `AZURE_DEVOPS_TOKEN` |
| Azure DevOps Server                         | 2022.1 (REST 7.1) | `AZURE_DEVOPS_TOKEN` |
| Self-hosted Forgejo                         | 16.0.0            | `FORGEJO_TOKEN`      |

Instances must be reachable over HTTPS with certificate verification enabled. Local delivery honors
the invoking shell's `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`, their lower-case forms,
`SSL_CERT_FILE` and `SSL_CERT_DIR`. Git transport, the early forge check and delivery use the same
captured settings, including after resume. The GitHub, GitLab and Azure API clients accept private
CA certificates from the named PEM file or certificate directories and support `socks5://` and
`socks5h://` proxy URLs. An unreadable certificate file
is reported by name. Proxy credentials stay private. Relative CA paths are anchored to the invoking
directory before a delivery worktree is created.

Older or unidentifiable servers fail version checks. Use a web base without a trailing slash,
including any GitLab or Forgejo installation prefix (such as `https://gitlab.example/install`).
Use the root web URL for GitHub.com and GitHub Enterprise Cloud. For Enterprise Server, specify the
full installation URL, including a path prefix when the instance uses one.

## Local setup

Before agents start, local `--pr` and `--ship` runs make one authenticated, read-only forge request
to check connectivity, token acceptance, project readability and the supported server version.
A refusal names the forge, failed step and reason. Resume repeats this check with the resuming
shell's captured settings. Token scopes and merge permissions are checked by the actual operations.
A resume that restores files (`--discard-workspace-changes`) checks after the restore, so delivery
programs in the restored files are available before the check and before any agent starts.
Runs without forge delivery and `--validate-only` keep their existing behavior.

Local `--push`, `--pr` and `--ship` runs require a clean checkout before agents start. Commit, stash
or remove staged, unstaged and unignored untracked changes named in the refusal. Finish or abort a
pending merge first. Changed submodule commit pointers count; files inside submodules do not.
`zeroshot resume RUN_ID --restart` does not repeat this check: the run continues on the checkout as it is,
so changes you make after a failure can be delivered with the run's own work. Runs without Git
delivery keep their normal behavior. Delivery shows Git's warning when a run adds an unregistered
embedded repository, but permits the gitlink; register it as a submodule when others need to clone it.

In-place delivery commits on the checked-out branch and pushes to the remote branch with the same
name, including any existing unpushed commits. `--pr` and `--ship` open the PR or MR from that branch
into a different upstream branch when configured, or the remote's default branch. If you're on the
target branch, start from a feature branch or use `--worktree`. Explicit `--push` can publish
`main`. A non-fast-forward push or forge policy refusal names the branch and stops delivery before
an agent repair round.

Delivery can publish existing committed work without creating another commit and confirm that same
published commit again on resume. Before a fresh PR/MR publication, it observes the configured target
and publishes the reviewed candidate on its existing base, including when the feature branch already
exists on the remote. An enforced branch update or a merge conflict can send the candidate through
repair and review. After an interruption during that update, select the last reviewed checkpoint
with workspace restoration to recover the earlier reviewed tree. Resuming with the retained
workspace keeps later changes.
Runs without a bound review reuse an unambiguous active review or open a new one, including
resumes before any delivery was recorded. Closed and merged reviews on a reused feature branch
belong to earlier runs. Bound review IDs retain terminal-review safeguards.
Resume recovers the current review's identity from the run lineage's
recorded delivery, including a confirmed review whose target reconciliation required repair,
timed out or was cancelled,
so older reviews on that branch do not make recovery ambiguous. A committed
candidate can still incorporate a diverged target without requiring another edit first; the integrated
result returns through review before publication.

For isolation, add `--worktree`. zeroshot creates a managed run branch in a retained worktree
and commits and pushes that matching branch. Its PR/MR targets the invoking branch's upstream,
or its own name without an upstream. The default base is your exact local HEAD, including
unpushed commits. To start from the upstream instead, use `--worktree --worktree-base remote`;
configure an upstream first, or explicitly choose `--worktree-base local`.

The invoking checkout's files, index, HEAD and branch tips stay unchanged. The new worktree
contains committed files only: dependencies, `.env` and other untracked resources are not copied,
linked or installed. Resume reuses the same workspace and attached run branch, while preserving
shared branch tips. If another checkout owns the saved branch, release it there before resuming.
Older local Git-delivery records without the working branch cannot resume safely. Preserve the
retained workspace, return to the intended attached branch, and start a new run from a feature
branch or with `--worktree`; zeroshot refuses recovery before restoring files or starting agents.
Worktrees remain after success and failure; inspect and remove them explicitly
with `git worktree remove PATH`. Use `git worktree list` from the invoking repository to find its
path. Hosted and named-target delivery keep their managed run branches.

GitHub and GitLab delivery use native HTTPS clients. To reuse a CLI login, sign in to the selected host with `gh` or `glab`.

```console
gh auth login --hostname github.com
gh auth login --hostname ghe.example
glab auth login --hostname gitlab.com
```

Local delivery reuses the selected host's login when its connection is empty. Explicit or saved
values take precedence; partial connections fail. Ambient tokens are bound to `GH_HOST` or
`GITLAB_HOST`; without a selector they apply only to GitHub.com or GitLab.com. Other hosts, including
`*.ghe.com`, require a matching selector, a per-host CLI login, or declared connection values.
Use `repo` and `read:org` for a classic GitHub PAT,
or `api` and `write_repository` for a GitLab PAT. Git fetch and push must also work.

GitHub.com, GitLab.com and Azure DevOps Services remotes identify themselves automatically. Other hosts need a configured
`gh`/`glab` login or explicit selection; a host configured in both CLIs needs explicit selection:

```console
zeroshot run --title "Example change" --input task.json \
  --template software-change --uniform-runtime-config runtime.json --pr \
  --source-provider source.gitlab --source-base-url https://gitlab.example/install
```

Use `source.github` for GitHub. The paired flags select the current remote's forge; they do not change
the remote. Supply them for GitLab installation prefixes.

## Azure DevOps

Sign in with `az login` to use your Microsoft Entra account for local delivery. Zeroshot requests
an access token for Azure DevOps at admission. For runs that may outlive that token, use a
personal access token (PAT) valid for the run or a hosted connection that refreshes it. For a
declared connection, put the access token in
`azure-devops.AZURE_DEVOPS_TOKEN`. For a shell token, set `AZURE_DEVOPS_ORG` to the complete
organization URL alongside `AZURE_DEVOPS_TOKEN`. Git fetch and push use your existing Git
credential helper, SSH key, or the source connection's Git credentials. For PR delivery, grant
Code read/write and Build read access for build validation. Boards mutations need Work Items
read/write access.

Azure HTTPS and `git@ssh.dev.azure.com:v3/ORG/PROJECT/REPO` clone URLs select the provider
automatically. The named-target identity uses `source.azure-devops`, `baseUrl` of
`https://dev.azure.com/ORG` and `repository` of `PROJECT/REPO`. Spaces in project and repository
names are URL-encoded in links and plain text in the repository ID.

Azure DevOps Server uses the HTTPS collection URL, including the virtual directory, such as `https://devops.example/tfs/DefaultCollection`. Select `source.azure-devops` and that full base URL, and bind a Server PAT to the collection. Install its CA on the executor when the certificate uses a private CA.

Azure Repos checks the active pull request and its target branch policies before completing it.
Build validation verifies the build definition, repository and temporary merge commit. Required
external statuses must identify the current PR iteration. A status published only on the PR,
without an iteration, leaves delivery waiting. Completion binds the reviewed
source commit and confirms the resulting merge commit. The Azure completion API has no atomic
check for the target branch. Avoid retargeting a PR during completion. Zeroshot checks the target
before and after the write and reports a mismatch if another editor changes it in that window.
Azure keeps linked work items open on PR completion. Use an issue node with `close: true` to
transition a specific item. See Microsoft’s [completion API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/update?view=azure-devops-rest-7.1)
and [iteration status documentation](https://learn.microsoft.com/en-us/azure/devops/repos/git/pull-request-status#iteration-status).

Automated review feedback uses the author's Azure identity, license and effective **Contribute**
permission on the target repository. The delivery credential needs access to identities, member
entitlements and repository permissions to verify other authors. Azure serves identity and
entitlement reads at `vssps.dev.azure.com` and `vsaex.dev.azure.com` under the same organization.
On Server 2022.1, the collection can verify the authenticated actor’s **Contribute** permission.
Server manages other users’ access levels separately and lacks the Services entitlement endpoint.
Their feedback remains available in the discussion and requires a maintainer to authorize repairs.
[Server access levels](https://learn.microsoft.com/en-us/azure/devops/organizations/security/change-access-levels?view=azure-devops-server)

## Docker and Platform

Contained runs need an exact Git source. Set `remote.forge` to the provider, repository and HTTPS
web base, separately from the Git locator:

```json
{
  "repository": "team/project",
  "branch": "main",
  "revision": "0123456789012345678901234567890123456789",
  "remote": {
    "url": "https://gitlab.example/install/team/project.git",
    "connection": "company-forge",
    "forge": {
      "provider": "source.gitlab",
      "repository": "team/project",
      "baseUrl": "https://gitlab.example/install"
    }
  }
}
```

The source connection supplies `GIT_USERNAME` / `GIT_PASSWORD` for HTTPS, or
`GIT_SSH_PRIVATE_KEY` / `GIT_SSH_KNOWN_HOSTS` for SSH. Declare the API token on the delivery node:

```json
{
  "kind": "git_delivery",
  "connections": { "company-forge": ["GITLAB_TOKEN"] }
}
```

Default API connections are `github.GH_TOKEN`, `gitlab.GITLAB_TOKEN`, `azure-devops.AZURE_DEVOPS_TOKEN` and `forgejo.FORGEJO_TOKEN`;
explicit bindings keep their names.
Named targets read the declared field names for both submission and resume. Native CLI aliases such
as `GH_ENTERPRISE_TOKEN` and `GITLAB_ACCESS_TOKEN` apply only to local runs.
One static connection can hold both transport and API fields; inline run values work too. GitHub uses
`GH_TOKEN`. An API field alone does not authorize a private clone or push. Agents receive only the
connection fields their own bindings declare.

## GitHub permissions and merge controls

**Who gets the credentials?** On Platform, the coding agent can edit the checkout without a
GitHub token. The source connection supplies Git credentials for clone and push. The
[`git_delivery` node](../reference/runtime-plan.md#git_delivery) uses `GH_TOKEN` for GitHub API
calls. It runs without a model. Keep GitHub credentials out of agent bindings. For local runs,
see [the limits of credential isolation](../concepts/runtimes-and-connections.md#renewable-local-github-delivery-credentials).

The [zeroshot GitHub App](https://api.github.com/apps/zeroshot-app) has write access to contents,
issues and pull requests. Actions, checks, commit statuses, metadata, repository administration
and organization administration are read-only. The App can read CI results but cannot change them.

**Who merges?** With `software-change`, `--pr` opens or updates the PR, handles feedback and waits
for CI. You merge it. With `--ship`, delivery also requests a merge once GitHub's rules for the
current PR head allow it. Approval inside the graph cannot satisfy a required GitHub review.

**Example.** On `main`, require one approving review and a check named `security`. A failed
`security` check blocks `--ship`. Like [GitHub](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-protected-branches/about-protected-branches#require-status-checks-before-merging),
zeroshot accepts completed checks marked `success`, `skipped` or `neutral`. To require a scan,
run `security` on every PR and have it fail if the scan fails or produces no result.

**Trace a PR to a run.** Use [`zeroshot list`](observe-and-control.md#inventory-and-current-status)
on the target that ran the graph. While delivery waits for CI or approval, follow progress with
[`zeroshot logs RUN_ID`](observe-and-control.md#resume-event-and-log-streams). The receipt isn't
available yet.

Once the run finishes, check `zeroshot status RUN_ID` for `metadata.deliveryReceipt`. Match the
repository, PR number and head SHA to `repository`, `pullRequestId` and `headRevision`. A
confirmed `--ship` merge also records `mergeRevision`.

## Scope and limits

`reviewResponses` contains replies to actual external review threads. Copy each thread's exact
`threadId` and supplied `version` (64 ASCII hexadecimal characters), with one reply per thread.
Internal reviewer feedback alone requires `reviewResponses: []`; a Git commit SHA or an internal
feedback field name cannot replace external thread metadata. Delivery still checks that the thread
and version are current before posting a reply or resolving it.

The built-in software worker's generated replies are validated before its response is accepted and
reviewers start. Malformed replies receive a field-specific correction in the same provider session,
using the existing limit of two corrections. Valid replies and empty arrays need no correction.
Custom graphs using `builtin.agent.software-worker@1` receive the same checks; other workers keep
their declared contracts. Saved-profile imports retain these checks through nested and repeated
imports while keeping their independent worker contracts. This runtime check does not rewrite saved graphs or already accepted
responses, which remain subject to delivery validation.

Invalid delivery metadata identifies the field or array element and its rule in the admission error,
or in run failure details and logs when generated during execution. `issueNumber` accepts a positive
decimal within the unsigned 64-bit range without leading zeros, a supported issue URL, or an empty
string in a full manifest. Descriptions must omit the reserved
`<!-- zeroshot-delivery:generated:v1:start -->` and
`<!-- zeroshot-delivery:generated:v1:end -->` markers; delivery owns that generated section.

`--task-from` accepts issue and PR URLs on the supported forges, plus Jira Cloud and Linear issue URLs. The graph's declared fields select the task text, review context and optional comparison. A read connection, Git checkout and publication node can use three different installations. [Resource inputs and credentials](issue-trackers.md)

Advances on the target branch alone leave the reviewed candidate intact in PR and merge delivery.
Delivery refreshes forge policy, required checks and review state for the published head. If the
forge requires the branch to be current, or confirms a conflict, a changed candidate goes back
through the graph's review before delivery completes. GitHub uses current policy to select direct
merge or a confirmed queue for the exact repository and target branch. Queue admission is bound to
the reviewed head. Merge delivery succeeds after the forge confirms the merged revision.

`reviewBaseRevision` records the confirmed comparison base or the captured target used in repair.
`sourceRevision` records the admitted source. Required checks on a branch head cover that head.
To require checks on the combined result before landing, configure the forge to enforce those
checks on the merge candidate. PR delivery can also hand off to an external merge queue.

When delivery recognizes a forge refusal of the run-branch push due to branch protection or missing
push permission, it stops with a policy refusal naming the run branch and the forge's message, without another
agent round. Local work is preserved: let delivery push its run branch, then
[resume the run](observe-and-control.md#restart-or-resume-a-failed-run). Other push rejections,
including generic pre-receive hook messages, first return to the repair loop. If the next rejected
push has the same branch, revision and reason in Git's ref-status line, delivery stops with a plain
refusal, preserving the work. Changing server messages outside that status line do not reset the
rule. A different revision or reason gets another repair attempt; a successful or exact-ref-confirmed
push clears the rejection. This applies to GitHub, GitLab, Azure Repos and plain Git delivery. Push failures
without a rejected ref-status line retain their existing handling.

Resume starts with fresh rejection memory. Once the cause is removed,
[select the `deliver` checkpoint](observe-and-control.md#restart-or-resume-a-failed-run) with
`zeroshot resume RUN_ID --from-checkpoint CHECKPOINT_ID` to retry the retained candidate without
another agent round. The resume keeps the current files. Add `--discard-workspace-changes` only
to restore the checkpoint's files and index as well, which discards later edits; preserve them
first. `zeroshot resume RUN_ID --restart` begins at the graph's entry and can run workers and
reviewers again before delivery, potentially changing the candidate.

Delivery preserves review identity across retries and confirms the integrated revision before
reporting a merge. Comment retries reuse the original publication; captured MR scopes refuse stale
base/head revisions. Required GitLab merge trains remain pending; synthetic merged-results
pipelines do not prove required CI for the captured head.

Delivery checks unresolved review conversations before requesting merge. Human feedback requires
fresh repository write/admin access on GitHub or active Developer-or-higher membership on GitLab.
GitHub App bot feedback is authorized by GitHub's API actor type and stable identity on the bound
repository when posted; removing the app later does not invalidate it. App actions attributed to a
human follow that human's permission rule. Names, bot suffixes and comment text confer no authority.

Authorized findings return through the existing worker and both reviewers. The worker supplies each
addressed conversation's exact ID and revision, a disposition (`addressed` or `declined`) and a concise
response. After both reviewers accept, trusted delivery posts the response and resolves only that
unchanged conversation, then confirms resolution with the forge. Edits or new replies require
reassessment. Forwarding a finding once never counts as resolving it. Unauthorized blocking
conversations require a repository maintainer; delivery explains the blocker without dispatching
repair or resolving it. Interrupted confirmation retains the exact reply receipt and approved
revision: delivery rechecks resolved conversations too and confirms reopening any changed thread
before repair can proceed. Failed receipt persistence or confirmation keeps resolution and merge blocked. Ignoring PR feedback suppresses
automated repair and responses while retaining these conversation gates and all forge protections.
Earlier verified conversation revisions remain checked during later repairs, including CI repairs
whose worker returns no conversation responses.

Trusted execution checkpoints preserve the exact reply and verified conversation revision across
controller recovery, including when a later CI repair returns an empty response list. Restarting or
rewinding graph work retains the latest owned conversation evidence, even with workspace
snapshots disabled. Before posting a reply, delivery waits for durable acknowledgement of its
authenticated author, unique response hash and approved conversation revision. It records the reply ID
and resolution confirmation as the effects settle. If the forge accepts
the reply but loses its acknowledgement, delivery reconciles that exact reply; it does not post again
or ask the worker to repair its own response. Missing or ambiguous publication evidence blocks delivery
for a maintainer to reconcile. A definitive authentication rejection retires the unposted intent
before delivery refreshes credentials and retries. These receipts
remain recoverable while delivery waits on CI or approvals. Delivery rechecks these retained conversations before feedback and merge
admission. Changes discovered there are durably acknowledged before delivery continues or requests
a merge, including partial settlement when a forge read fails. Failed acknowledgement preserves the
previous receipts, including when removing the last conversation, so subsequent feedback and merge
attempts must retry that checkpoint. Recovery reconciles receipts acknowledged before a runtime or controller failure before
continuing the run. Compact receipt storage is bounded across repair rounds; reaching its limit stops
further automated replies and resolution with a maintainer intervention diagnostic.

When a reviewed response is replayed after recovery, an unrecognized resolved revision requires
reassessment through the same repair loop.

A GitHub merge rejection returns to conversation repair only when its complete forge response names
that blocker and a fresh read confirms it. Unknown API/schema failures retain their normal handling.

Delivery failures name the project, source and target branches, and the review and head revision
when known. They also list the last confirmed publication, so a failed `--ship` can still identify
the branch and PR/MR already available on the forge. A closed review must be reopened with its
original branches before resuming. An already merged review can confirm delivery in merge mode
with a clean workspace at its exact reviewed head; remaining work needs a new run from the target
branch. When GitLab rejects a merge with HTTP 401 but a fresh authenticated read succeeds, delivery
reports missing merge permission; grant the token that permission before resuming.

The GitLab adapter makes slash-leading generated prose literal with a Markdown backslash escape,
including endpoint descriptions such as `/health returns 200` and quick-action-looking text such as
`/close`. Existing escapes remain unchanged. The same conservative escape applies to slash-leading
lines inside code examples, without parsing Markdown or maintaining a command catalog. This normalization
also applies to comments before publication hashing and durable intent; retries reuse the same
write-once publication.

Generated GitLab MR titles lose leading `Draft:`, `[Draft]`, and `(Draft)` prefixes (case-insensitively,
including repeated prefixes). Empty results become `Zeroshot change`. Titles are limited to 255 Unicode
characters; shortened titles retain the complete original once in the generated description section.
The same title normalization runs before generated delivery commits, including repair commits pushed
to an existing MR, so GitLab's push processing cannot mark it draft from zeroshot's commit message.
Creation, refresh, and confirmation use the same canonical metadata, including for custom graphs.
An existing MR without generated markers keeps its description and gains an appended generated section.
Refresh replaces only the generated markers' contents and preserves surrounding human text; incomplete,
duplicated or reversed markers are refused. A draft
deliberately applied after creation keeps its existing title and draft status during refresh.

GitLab `--pr` readiness, human-review handoff and `--ship` merging use the same required-CI policy.
When the project's **Pipelines must succeed** setting (`only_allow_merge_if_pipeline_succeeds`) is
explicitly `false`, CI is `NotRequired`: an absent, pending, running, successful, failed, skipped or
canceled optional pipeline does not gate delivery. This never reports optional CI as `Passed`, and
projects without CI gain no new wait. When the setting is `true`, missing or running captured-head
CI stays pending, successful CI passes, failed CI follows the repair path, and skipped CI passes
only if the project explicitly allows it. Missing or unknown policy cannot bypass CI. Drafts,
conflicts, discussion policy, human approval for merging, and other forge gates still apply;
merge submission remains SHA-guarded and requires authoritative confirmation of the merged revision.

On fast-forward and semi-linear GitLab projects (`merge_method` `ff` or `rebase_merge`), a target
branch that advances after the MR opens makes GitLab report `need_rebase`. Delivery then fetches the
exact current target and merges it into the run branch locally, without asking GitLab to rebase, and
the changed candidate returns through repair and review before it is published again. If GitLab still
requires a rebase although the candidate already contains that target, delivery stops with a refusal
naming the merge method and target revision.

GitLab can omit both merge and squash commit SHAs after a fast-forward merge. Delivery confirms
completion by proving that the exact reviewed head is on the target branch, including when the
target has advanced again. Missing evidence keeps the merge unconfirmed.

Resuming accepts intentional commits pushed to the run branch. If the complete restored candidate
already matches its published tree and no merge is pending, delivery reuses that commit without another
work round. Pending merges retain their normal reconciliation path. Different
local content is preserved and returns to the review loop. Discovery checks every review from the run
branch across bounded complete pages before validating its target; retargeted or ambiguous reviews
are refused rather than duplicated.
GitLab briefly rechecks a lagging merge-request head against the branch ref, including after
publishing an integration and before updating MR metadata. Persistent disagreement
stops with both revisions in the diagnostic instead of polling indefinitely.

If a worker rewrites history after publication, delivery refuses further publication. For a local
run, restoring a checkpoint replaces files and the index but keeps the attached branch at its
current tip. A checkpoint alone therefore cannot recover the published ancestry.

To continue the same local run and review without rewinding the branch, first preserve any work
you need by committing it on the run branch or saving it outside the checkout. Fetch the published
branch from its delivery remote, merge its head into the run's attached branch, and resolve and
commit any conflicts. Run the Git commands in the retained run workspace, using its managed
worktree for `--worktree` runs. Then select a checkpoint taken before the rewrite:

```console
git fetch REMOTE refs/heads/BRANCH
git merge --no-edit FETCH_HEAD
zeroshot checkpoints RUN_ID
zeroshot resume RUN_ID --from-checkpoint CHECKPOINT_ID --discard-workspace-changes
```

Use the actual delivery remote and branch for `REMOTE` and `BRANCH`. The merge preserves the
rewritten local commits and adds the published ancestry. The checkpoint restores its candidate
files and index while keeping that merged tip attached; it discards current tracked, staged,
untracked, and ignored files. If you cannot merge the histories, keep the old workspace for
inspection and start a new run on a new feature branch based on the fetched published head.
Neither procedure requires a force-push.

For a named target, use `zeroshot checkpoints RUN_ID --target NAME`, then
`zeroshot resume RUN_ID --from-checkpoint CHECKPOINT_ID --discard-workspace-changes --target NAME`
with a checkpoint taken before the rewrite. The flag makes the target restore its retained checkout
from that checkpoint; without it the rewritten checkout is kept and delivery refuses again.

## Forgejo

Forgejo is never identified automatically. Select it with `--source-provider source.forgejo` and
`--source-base-url https://forge.example`, including the installation path when there is one, or
with the equivalent `forge` object in a source file, as shown for GitLab:

```console
zeroshot run --title "Example change" --input task.json \
  --template software-change --uniform-runtime-config runtime.json --pr \
  --source-provider source.forgejo --source-base-url https://forge.example
```

The Forgejo API uses HTTPS. Git checkout and push can use HTTPS or SSH. For a private certificate
authority, use the `SSL_CERT_FILE` setting described above.

The token is `FORGEJO_TOKEN` from the delivery connection: the default `forgejo` connection or the
connection the delivery node declares, as shown for GitLab above. A self-hosted instance has no
native login. To supply an environment token, set `FORGEJO_HOST` to the exact installation URL and `FORGEJO_TOKEN` to its token. See [read credentials](issue-trackers.md#read-credentials). The scopes are
`read:user` and `write:repository`, and the token's user needs push access. `check_access` refuses a
read-only token before agents start.

Required checks come from the rule in effect for the target branch, read through the branch
endpoint: `enable_status_check` and `status_check_contexts`, with `*` and `?` patterns. Approvals
come from `required_approvals`.

**Protect the target branch.** Without an enabled status check, a pull request whose CI has not
reported yet has no statuses and counts as not required, so `--ship` can merge before CI starts.
Enable a status check on the target branch for CI-gated delivery.

A failed check carries the failed Forgejo Actions job logs into repair, with the same budgets and
redaction as GitLab. Statuses from other CI systems contribute their status line only. Without
Actions read access the status lines remain and the diagnostic says why details are missing.

`--ship` merges with the repository's default merge style when it is allowed, otherwise with the
first allowed style. It pins the reviewed head with `head_commit_id`, never forces or schedules a
merge, and keeps the head branch.

Zeroshot rechecks the target just before submitting the merge. Forgejo uses the PR's target branch at
merge time, so avoid retargeting during delivery. If a request's outcome is uncertain, Zeroshot
observes the PR for confirmation while its controller is active.

`mergeable: false` is rechecked three times, two seconds apart, before it counts as a conflict,
because Forgejo also reports it while its own conflict check runs.

PR delivery confirms the review head and its required checks. In merge delivery, a confirmed
outdated-branch refusal or a fast-forward-only merge requirement can trigger target integration
and another review. Forgejo delivery lacks review comment intake, conversation resolution and
merge queue support.

## Issue nodes

`builtin.issue-delivery.write@1` is a trusted verifier that files issues and updates existing
issues in authorized repositories, projects and teams. It uses no agent or model. Bind it with:

```json
{
  "kind": "issue_delivery",
  "maxIssues": 10,
  "destinations": ["https://github.com/acme/roadmap"],
  "connections": { "github": ["GH_TOKEN"] }
}
```

For a source-independent write, select one named connection per node. For example, the following binding authorizes Jira writes in the `PAY` project. Set the named fields in the connection and keep the token out of the graph.

```json
{
  "kind": "issue_delivery",
  "destinations": ["https://acme.atlassian.net/projects/PAY"],
  "connections": {
    "roadmap": [
      "RESOURCE_PROVIDER",
      "RESOURCE_BASE_URL",
      "JIRA_EMAIL",
      "JIRA_API_TOKEN",
      "JIRA_CLOUD_ID"
    ]
  }
}
```

`RESOURCE_PROVIDER` is `tracker.jira` here. Use `tracker.linear` with `LINEAR_API_KEY` and a `https://linear.app/WORKSPACE/team/TEAM` destination for Linear. A named forge connection uses its `source.*` provider and API token. Declare `RESOURCE_WEB_URL` on the same connection when accepting a verified alias. Nodes using named resource credentials require explicit destinations. One graph can bind separate nodes to different installations. [Connection fields](issue-trackers.md#read-credentials)

With a source-bound forge connection, `destinations` defaults to the source repository. An explicit empty list grants zero destinations.
For Azure Boards, the default destination is the source repository's **project**. To allow another
project in the same organization, list its project URL, for example `https://dev.azure.com/acme/Roadmap`.
A project destination permits writes to work items throughout that project, including items used by
other repositories. Other forges use repository URLs on the source forge's provider and web base.
A source without a remote is on GitHub.com.
GitHub Enterprise, GitLab subgroups and HTTPS instances installed under a path prefix are supported.
GitLab namespace and project names such as `issues` or `commit` are accepted; `/-/` separates
project routes from repository paths.
Azure Boards uses `azure-devops.AZURE_DEVOPS_TOKEN` with Work Items read/write access.
Use `gitlab.GITLAB_TOKEN` or `forgejo.FORGEJO_TOKEN` for those forges. GitHub tokens need
**Issues: write**, GitLab tokens need **api** scope (a project token reaches only its own project),
and Forgejo tokens need **write:issue**, with access to each destination.

Before the first issue write, the node checks the server version using the same supported versions
listed above. Unsupported or unidentifiable servers refuse the list without writing. This read-only
check is cancellable and cached for the running controller; a resumed controller checks again.
Azure DevOps Services and GitHub Cloud do not require a server-version lookup. Empty lists and local input refusals make no request.

The input has one field, `issues`, normally bound from upstream structured output or run input:

```json
{
  "issues": [
    {
      "url": "https://github.com/acme/roadmap",
      "title": "Checkout fails for large carts",
      "body": "Steps to reproduce…",
      "labels": ["bug"],
      "comments": ["First note", "Second note"]
    },
    {
      "url": "https://github.com/acme/roadmap/issues/123#issuecomment-9",
      "labels": ["confirmed"],
      "removeLabels": ["needs-triage"],
      "comments": ["Fixed by this run."],
      "close": true
    }
  ]
}
```

A container URL requires `title` and accepts `body`, `labels` and `comments`. An issue URL accepts `title`, `body`, `labels`, `removeLabels`, `comments` and `close`. Supply only the fields you want to change. Optional `null` values mean absent. Unknown fields and a label in both label lists
are refused. GitHub and Forgejo issue paths are `/owner/repo/issues/NUMBER`; GitLab uses
`/group/subgroup/project/-/issues/IID`. Query strings and fragments are dropped. A named forge
connection with an explicit repository destination also accepts native pull request or merge request
URLs for entries containing only `comments`. Each comment uses the standalone publisher's identity
and recovery checks. Self-hosted destinations include the installation prefix.
On GitHub and Forgejo, the node checks the issue number and resource type before modifying
an existing issue. An issue URL that identifies a pull request fails that entry.

The node checks the entire list before the first write. Every local refusal identifies its entry
and writes nothing. `maxIssues` defaults to 10 and permits 1–1,000 entries per execution. Each of
`labels`, `removeLabels` and `comments` permits 100 items per entry. There is no separate text-size
limit: the existing 1 MiB node-input ceiling and the forge's own limits apply. An empty list succeeds.

Azure Boards creates the project's default requirement type (for example, User Story in Agile).
Use `https://dev.azure.com/ORG/PROJECT/_workitems/edit/NUMBER` for updates. Labels map to
`System.Tags`. Closing selects a state in the work item type's `Completed` category. The node
checks the work item's project and revision before changing it.

Jira can select a project issue type through `JIRA_ISSUE_TYPE`. Pass required create and transition fields as JSON objects keyed by Jira field IDs via `JIRA_CREATE_FIELDS` and `JIRA_TRANSITION_FIELDS`. Use `JIRA_DONE_TRANSITION` or `LINEAR_DONE_STATE` to select a specific completed outcome when the destination offers several. Linear labels belong to its workspace or team.

New issues are created with their labels, then comments are posted in order. Existing issues add
labels, remove labels, post comments in order, then close last. An entry stops at its first failure.
Removing a label the issue does not carry and closing an already closed issue succeed. Labels
are tried without creating label definitions or checking permissions beforehand. GitLab may create
unknown labels as part of its issue API operation. Forgejo needs label IDs, so the node reads and
caches each repository's label catalogue per execution; an unknown added label fails that entry
before filing. In a live GitHub test, creating an issue with an unknown label under a token with
repository write access also created that label. The node reads back GitHub labels after a requested change. If GitHub silently
drops one, the entry fails and reports its name. A continuation can repair the labels on the
recorded issue. The node never calls a label-definition mutation endpoint itself.

Not-found, gone, locked and validation refusals fail that entry and allow later entries to run.
Long forge reasons may be abbreviated in diagnostics; this does not stop later entries.
Every failed entry and its forge reason are recorded separately in the run log. The final error
carries a bounded summary and points to those logs, which also list issue URLs written, including
partial entries. Authentication rejection, rate limits, server errors and network failures stop the list.
A definitive refusal leaves the write available on continuation. The node reserves each issue creation
and comment in durable lineage storage before submitting it. If execution loses the response, Jira
Cloud checks the operation property, creator and content in the bound project or issue. Linear checks
the caller-assigned UUID, creator, content and destination. A later continuation can recover a Jira
issue after it appears in project search. On other forges an ambiguous issue creation or managed issue
comment stops with `delivery_unconfirmed`. Verify the issue or comment at the reported destination.
Continuing that attempted write preserves the reservation and does not send a duplicate.

Issue creation identity includes the logical node, destination, title and body. Comment identity
includes the node, issue, text and occurrence among identical comments in the entry. Repeating a
created issue with extra comments sends only the new comments. Edit, label and close operations run
again. A confirmed URL survives workspace rollback, loops, mapped items and continuations. Issue
nodes serialize writes in a run and pace GitHub content creation. GitLab quick-action lines in
descriptions and comments are escaped so the text stays literal.

Output is exactly `{"issues":[{"url":"https://github.com/acme/roadmap/issues/123"}]}`: one issue
web URL per input entry, in order. It contains no comment URLs. The schemas are exposed as
`native_v2_issue_delivery::issue_input_schema` and `issue_result_schema`; declare no verifier
signals and a null diagnostic. Bind `issues` from state and consume the output using ordinary
write bindings. Strict agent output lanes normalize optional `null` fields before binding.
Caller input keeps its authored types; the node also accepts narrower input schemas that omit
unused optionals or type them as `null`.

Issue nodes may appear anywhere an executable may appear, including loops and maps, after Git
delivery or comment delivery, and several times in one graph. They do not modify the workspace or
satisfy a required-delivery policy. Local and Docker targets retain the records. Other hosts must
advertise `openengine.issue-delivery/v1` and supply durable lineage storage; unsupported hosts
refuse before work starts.

## Return changes to a parent run

For [checkout and return](run-handoffs.md), put a single push-only delivery in the
child profile. The controller verifies the returned commit against the dedicated
snapshot branch. When a trusted delivery validator is configured, it runs against
the isolated candidate. A validator that changes the candidate invalidates the
return. Put the parent’s delivery after the outermost join that receives changes,
so it covers the integrated result.
