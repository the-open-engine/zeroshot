---
description: 'Choose local execution, a self-hosted target on Docker or Kubernetes, or zeroshot Platform. Connect a target and prepare its source and credentials.'
---

# Targets

A target accepts your runs and provides access to their history. To submit through Platform
and execute on your own machine, [register a runner](../guides/registered-runners.md).

| Target                        | Use it for                              | Source                                             |
| ----------------------------- | --------------------------------------- | -------------------------------------------------- |
| Local                         | Work in a folder on your machine        | Your existing files, including uncommitted changes |
| Direct (Docker or Kubernetes) | Run on infrastructure you manage        | An exact Git revision or a managed file workspace  |
| Hosted                        | Use a service such as zeroshot Platform | An exact Git revision or a managed file workspace  |

Local and Direct targets work without a zeroshot Platform account.
[See what the CLI connects to.](../reference/installation.md#network-access)

The model provider still receives the code and context its agent needs. Self-hosting the target
does not make model processing local.

## Manage named targets

Use `zeroshot target list` to see each registered name, origin and hosted/direct kind, including
the built-in `platform` target. Add `--json` for machine-readable output. Listing reads local
configuration and prints no stored login data or device token.

```console
zeroshot target list
zeroshot target remove old-target
```

Removal deletes the local registration, its stored login and saved resume permissions. It does not
contact the target or stop its runs. You can then register that name again with `target add`.
The built-in `platform` target and unknown names are refused. `target remove NAME --json` returns
a removal receipt. If cleanup fails, the registration remains so you can retry.
On Linux, removal clears both credential stores after a store switch. Older file-store selections
may also require access to Secret Service to finish cleanup.

## Run locally { #local-controller }

Omit `--target` for a local run. Add `--cwd FOLDER` to choose the workspace; otherwise zeroshot uses
the invoking folder. A folder inside a Git checkout resolves to its root. Input and configuration
file paths remain relative to where you invoked the command.

Local agents edit this workspace as your user. With `--delivery none`, Git is optional. Install and
sign in to every agent CLI your runtime plan uses. zeroshot checks for executables before starting;
a missing login fails at the agent's first turn.

Keep the workspace separate from the active zeroshot state directory. Independent workspaces can
run concurrently, but overlapping folders cannot. Set `ZEROSHOT_STATE_DIR` outside the workspace
if needed.

Local Codex and Claude runs respect configured permission policies. When none is configured,
zeroshot may add permission-bypass flags. Reviewers share the workspace; their instruction not to
edit reviewed files is not filesystem isolation. See
[local authentication and permissions](../reference/target-runtime.md#local-workspace-and-authentication)
for each harness's behavior.

### Workspace snapshot disk usage

Workspace checkpoints omit subdirectories containing a valid
[`CACHEDIR.TAG`](https://bford.info/cachedir/), before copying them into staging. The workspace root
and `.git` trees are always retained. Omitted caches stay in the live workspace during capture;
restoring a checkpoint removes stale caches, and build tools regenerate them as needed. Older
checkpoints still restore any cache data they contain.

Untagged ignored files and directories, including `node_modules/` and existing `target/` directories
without a valid tag, remain included. Where filesystem cloning is unavailable, staging needs another
copy of the included workspace data as well as checkpoint storage. Concurrent runs increase peak
usage. Remove unnecessary build artifacts or keep large generated directories outside the workspace
when disk space is tight.

Restic failures report the operation and failure stage or exit status without exposing private
child output. A failed backup leaves the previous published checkpoint available.

## Run a Docker target { #direct-target }

The Docker image includes zeroshot and its core agent CLIs. It is published for `linux/amd64`.
Start a persistent target and register it with your CLI:

```console
docker run --detach --restart unless-stopped --name zeroshot-target \
  -p 127.0.0.1:8080:8080 \
  -v zeroshot-data:/var/lib/zeroshot \
  ghcr.io/the-open-engine/zeroshot-target:latest

zeroshot target add local-target \
  --url http://127.0.0.1:8080 \
  --direct
```

!!! danger "Direct targets have no authentication"

    Keep the port on loopback or a trusted private network. Before broader exposure, add an
    authenticated reverse proxy that forwards WebSockets.

Add `--target local-target` to run and observation commands. Open `http://127.0.0.1:8080/ui/` for
profiles and run history. The `zeroshot-data` volume preserves both when the container is recreated.
If you change the browser origin, set `--public-origin` to match it.

Docker must be running. The restart policy recovers from reboots and unexpected exits; after a
manual stop, use `docker start zeroshot-target`. Interrupted runs are marked lost. If recovery data
exists, continue the run with `zeroshot resume RUN_ID --target local-target`.

Git-backed runs on direct and hosted targets use an exact remote revision. PR review URLs supply
the source directly. When selecting source from a client checkout, `--cwd` chooses that checkout.
Its upstream takes precedence. Otherwise zeroshot selects the unique eligible HTTPS or SSH remote.
For ambiguous remotes, set an upstream or pass
`--repository` with a credential-free clone URL or GitHub `owner/name`. Use `--branch` and
`--revision` to select a branch and exact commit. Detached worktrees need repository and branch
overrides. Generic Git transport requires a target advertising `openengine.git-transport/v1`.

Targets that support [managed file workspaces](execution.md#file-workspaces) can run without a Git source.

If a submission reply is lost, zeroshot retries with the same submission key. If it still cannot
confirm the result, check `zeroshot list --target NAME` or rerun with the reported
`--submission-key KEY` to recover the same run.

### Image tags and remote hosts

Pin `ghcr.io/the-open-engine/zeroshot-target:X.Y.Z` or an image digest for a stable deployment.
`latest` advances with releases; `sha-COMMIT` tags identify their source.

For a remote machine, keep its port on loopback and open an SSH tunnel:

```console
ssh -N -L 8080:127.0.0.1:8080 USER@HOST
zeroshot target add remote-target --url http://127.0.0.1:8080 --direct
```

Keep the tunnel open. If port 8080 is taken locally, forward another port and set the target's
`--public-origin` to that origin, such as `http://127.0.0.1:18080`.
The [target image README](https://github.com/the-open-engine/zeroshot/blob/main/docker/zeroshot-target/README.md)
covers proxies, Docker access and image builds.

## Run a Kubernetes target { #kubernetes-target }

The public Helm chart deploys a single direct target. It requires a Linux `amd64` node, a writable
volume that supports POSIX ownership and permissions, and a namespace that allows the target to
start as root so it can launch isolated worker UIDs.

```console
helm upgrade --install zeroshot-target \
  oci://ghcr.io/the-open-engine/charts/zeroshot-target \
  --namespace zeroshot --create-namespace --wait
kubectl --namespace zeroshot port-forward service/zeroshot-target 8080:8080
```

Keep the port forward open. In another terminal, use a Zeroshot CLI release that matches the target.

```console
zeroshot target add kubernetes --url http://127.0.0.1:8080 --direct
zeroshot list --target kubernetes
```

Use `--target kubernetes` for runs and observation commands. Open `http://127.0.0.1:8080/ui/` for
profiles and run history. Any workload that can reach the target's ClusterIP Service can submit runs.
Restrict network access to trusted workloads.

Helm selects the newest stable chart and its matching image. Pass `--version X.Y.Z` to pin a release
on install or upgrade. A pod replacement interrupts active runs. The persistent volume preserves
profiles and run history. See the [chart guide](https://github.com/the-open-engine/zeroshot/blob/main/charts/zeroshot-target/README.md)
for storage and proxy settings, uninstall behavior, and Docker access.

## Use a ChatGPT subscription on a direct target { #direct-chatgpt }

Docker and Helm targets support one shared ChatGPT login by default. Sign in once per target,
then select that login on the Codex/OpenAI nodes that should use it. Use a separate target and
volume for each account.

!!! danger "Sign in only on a trusted target"

    Anyone who can submit runs can use the account's quota. Setup scripts run as root and can
    read the login. Restrict access to the target, trust the code you run and protect volume backups.

Run the command for your target, then follow the link printed by Codex and enter the device code
in your browser.

- [Docker](#direct-target) — `docker exec -it zeroshot-target codex login --device-auth`
- [Helm](#kubernetes-target) — `kubectl -n zeroshot exec -it deployment/zeroshot-target -- codex login --device-auth`

Use this runtime with `--uniform-runtime-config`. Choose a model listed in Codex for the signed-in
ChatGPT account. An OpenAI API model ID may be unavailable with a subscription.
For an exact runtime, place the same `harnessConfig` on each agent that should use the account.

```json
{
  "harness": "codex",
  "provider": "openai",
  "model": "gpt-6.2-sol",
  "harnessConfig": { "options": { "auth": "chatgpt" } }
}
```

Omit API keys, endpoint overrides and `harnessConfig.args` on these nodes. Other nodes keep
their usual connection requirements. A missing or expired login that cannot be refreshed fails
the run. Sign in again and resume it. Local runs use the local Codex login without this option.
Hosted targets, including Platform, do not support this option.

Codex stores the refresh credential unencrypted in the owner-only file
`/var/lib/zeroshot/chatgpt/auth.json` on the target volume. Workers receive a short-lived access
token through the Codex app-server connection. To check the login, replace `codex login --device-auth`
above with `codex login status`. To remove the login or switch accounts, stop active runs and use
`codex logout`. Replacing the container or pod keeps the login on the volume.

## Use a hosted target { #hosted-target }

For zeroshot Platform, run `zeroshot target login platform`, then use `--target platform`.
To register another hosting service:

```console
zeroshot target add production --url https://TARGET_ORIGIN
zeroshot target login production
```

The service manages login, source access, organization connections, queues and capacity.
See the [Platform docs](https://app.zeroshot.sh/docs) for its setup.

### API keys

For CI, sign in as a human and create a delegation:

```console
zeroshot target login platform
zeroshot delegation create ci
```

Store the one-time `api_key` as `ZEROSHOT_API_KEY` in your CI secret store. It carries your current
permissions. Keys expire after 90 days by default; `--expires-in-days` accepts 1–365.
Set `ZEROSHOT_ORGANIZATION` to the organization UUID when a user key needs organization selection.

Organization owners and admins can create an organization delegation instead:

```console
zeroshot delegation create release --owner org --organization ORGANIZATION_UUID
```

Organization keys stay in their organization. Omitted profile and connection scopes follow the
owner's scope. Keep provider and source credentials in their usual connections.

Unset `ZEROSHOT_API_KEY` and use human login to manage delegations, [registered runners](../reference/target-runtime.md#manage-registered-runners)
and [saved environments](../reference/environments.md). Create a replacement key before revoking the old one.

```console
zeroshot delegation list
zeroshot delegation key create DELEGATION_ID --name rotation
zeroshot delegation key revoke DELEGATION_ID OLD_KEY_ID
zeroshot delegation disable DELEGATION_ID
```

Revocation blocks further calls; already accepted runs continue.

### Workspace export protocol

To download files, see [Download a retained workspace](../guides/observe-and-control.md#download-a-retained-workspace).
For hosting integrations, see the [workspace export contract](../reference/target-runtime.md#workspace-export-protocol).

## Sizes and supported agents

Run `zeroshot target sizes NAME` to list available sizes; add `--json` for structured output.
Runtime size overrides environment size. If neither is set, the target uses its default.
Local execution and direct targets offer `host`, using
the machine's resources. The target decides which other sizes are available.

Official local builds include contributed adapters; Platform and the default Docker image include
core adapters only. Check [harness support](../project/harness-adapters.md) before choosing a runtime.
[Target discovery](../reference/target-runtime.md#discovery-and-sizes) specifies size and adapter negotiation.

## Source and delivery credentials

Local Git operations can reuse your Git authentication. GitHub, GitLab, Azure DevOps and Forgejo
support PR or merge request delivery. Other Git hosts support checkout and push. [Forge setup](../guides/forge-delivery.md)

In-place local delivery commits on the checked-out branch and pushes to the remote branch with the
same name, including any existing unpushed commits. `--pr` and `--ship` target a different upstream
branch when configured, or the remote's default branch. If you're on the target branch, start from
a feature branch or use `--worktree`. Explicit `--push` can publish any checked-out branch,
including `main`. Non-fast-forward pushes and forge policy refusals stop delivery before an agent
repair round.

`--worktree` selects a separate retained worktree on a managed run branch. It starts at local HEAD,
including committed unpushed work. `--worktree-base remote` fetches the invoking branch's upstream;
without one, configure it or choose `--worktree-base local`. Delivery commits and publishes that
same managed branch. PR/MR targets use the invoking branch's upstream, or its own name when none
is set. zeroshot verifies the target before starting agents.

The invoking checkout's files, index, HEAD and branch tips remain unchanged in worktree mode.
Only committed files enter the new worktree; ignored dependencies, `.env` and untracked resources
are neither copied nor linked, and zeroshot performs no dependency setup. Both successful and
failed worktrees remain for inspection. Resume uses the recorded workspace and keeps HEAD attached
to its run branch without rewinding shared refs. Remove it explicitly with
`git worktree remove PATH` after inspection. Named targets and hosted runs keep their managed run
branches and do not use these local flags.

Contained targets do not inherit your Git login. `--source-connection KEY` selects transport
credentials: `GIT_USERNAME` and `GIT_PASSWORD` for HTTPS, or `GIT_SSH_PRIVATE_KEY` and
`GIT_SSH_KNOWN_HOSTS` for SSH. These credentials are separate from agent model connections.

For direct GitHub.com HTTPS checkout the CLI prefers the target's `github.GH_TOKEN`,
then the submitting account's saved `github.GH_TOKEN`. This automatic checkout grant covers
only the primary source. A delivery step needs its own access. See
[direct queueing](../reference/target-runtime.md#queue-a-direct-submission-on-the-cli-machine)
for saved provider credentials and dispatch. To forward
local `GH_TOKEN` for GitHub.com checkout and delivery, pass `--forward-gh-token` to `run`, `resume`
or `stack submit`. The flag fails if the token is unset and does not apply it to another Git host.
It can also fill a declared `GH_TOKEN` connection field and support direct-target `--task-from`
resolution. Model nodes use their declared connections or the [direct target ChatGPT login](#direct-chatgpt).

Transport secrets stay out of source records, history and checkpoints. Direct-target resume keeps
the original source authorization and resolves fresh values. The submission receipt reports the
selected repository, branch and revision; uncommitted files stay on the client.

Direct targets (`zeroshot target serve`) support suspension, wait verifiers and vector reads. Suspended attempts retain the same exclusively claimable workspace and checkpoints as failed attempts, including across target restart. Continuation preserves files changed after the checkpoint and resolves fresh credentials against the original admitted requirements.

## Requests on targets

Direct targets support `answer --target NAME` and `inbox list/show --target NAME` and advertise
`request_ask: {"kind":"openengine.request-ask/v1"}`. Request suspension retains the workspace; an
answer uses the existing resume route, fresh credentials matched to the original authorization,
and a successor with no earlier node rerun. `--forward-gh-token` follows resume's rules. Requests
have a 7-day default deadline and a 30-day maximum. A late answer continues through the request's
`timeout` error; direct targets have no timer, and inbox reads never continue runs. Hosted inbox
reads require advertised routes in the independent `hosted_inbox` extension, kind
`openengine.hosted-inbox/v1`. Vector reads need only `openengine.run-vectors/v1`.
See [Ask a person](../guides/ask-a-person.md).

On a local or direct target, a run keeps its original ID across suspension, answers and checkpoint
retries. Status, logs and checkpoint selection use that original ID. A Docker
or Helm target keeps the handoff records on the same persistent volume as its run storage.
