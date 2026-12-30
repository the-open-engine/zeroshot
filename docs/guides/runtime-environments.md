---
description: 'Configure setup commands, startup commands and environment variables for local and Docker target runs.'
---

# Prepare a runtime environment

Local controllers can suspend long waits with the host-only
[`ZEROSHOT_WAIT_IN_PLACE_THRESHOLD` setting](observe-and-control.md#restart-or-resume-a-failed-run).
Supply it when launching or resuming a local controller, independently of runtime definitions
and the environment available to graph workers.

Run submissions accept an `environment` field alongside `runtime`. This example uses a Docker target:

```json
{
  "environment": {
    "setup": "apt-get update && apt-get install -y jq",
    "startup": "npm ci",
    "variables": { "CI": "true" },
    "contextRepositories": [
      { "repository": "acme/shared-library", "branch": "main" },
      { "repository": "acme/api-contracts" }
    ]
  }
}
```

Profiles contain graph and agent settings and have no environment reference. Supply the concrete
definition when submitting a run. With the CLI, put the contents of `environment` above into a JSON
file and pass `--environment FILE` alongside your profile. `--no-environment` sends an explicit empty
definition (`{}`), which bypasses defaults on hosts that provide them. Omitting both flags leaves
selection to the host. Direct Docker uses the base environment when none is supplied.
[Stack](stacks.md) manifests also accept a top-level `environment`; the definition applies to each
run in that stack, while omission allows the host to resolve each repository's default.

Set an optional `size` in the same definition to choose a machine for this environment.
For example, `{"size":"large","startup":"npm ci"}` requests `large` on a target that offers it.
An explicit runtime size wins. If both sizes are absent, the target uses its default.
An unavailable choice fails admission. See [target sizes](../reference/target-runtime.md#discovery-and-sizes).

Hosts may provide saved environments and choose repository defaults before accepting a run.
zeroshot executes the resolved definition and preserves it for queued and resumed attempts; it
does not store environment resources or interpret repository defaults. The local UI has no
environment catalog or selector. Connection values come from the existing target connection
mechanism and never belong in scripts or public variables. Only explicitly declared hook
connections reach preparation; node connections remain independently declared.
If installation needs private registry access, add
`"connections": { "package-registry": ["NPM_TOKEN"] }` to the definition.
The CLI can collect hook credentials for a definition you supply. When a host selects a default,
its connection store must supply those credentials; the CLI does not inspect saved environments
to discover additional secrets in your shell.

For a delivery-free file run, select `--workspace`. Locally, setup and startup run in the selected
in-place folder or the prepared managed workspace. On targets, setup runs in the run root before
workspace inputs are materialized; startup runs in the workspace after the inputs are ready. An
empty environment is supported; workspace mode refuses `contextRepositories`. Recovery keeps the current folder or managed workspace by default. Explicit file restoration requires checkpoint support and discard consent. See
[File workspaces](../concepts/execution.md#file-workspaces) for placement and cleanup behavior.

## Provider timeouts

Set these variables on the controller process when launching or resuming locally, or on the
direct target service for Docker and Helm. The Helm chart exposes `providerRetryTimeout` and
`subscriptionWaitTimeout`. A graph's environment variables cannot override them.

- `ZEROSHOT_PROVIDER_RETRY_TIMEOUT` defaults to `5m` for a temporary provider outage, a stalled
  agent or a connection lookup. An invalid or zero value keeps that default.
- `ZEROSHOT_SUBSCRIPTION_WAIT_TIMEOUT` defaults to `24h` on eligible targets. Set it to `0` to
  disable automatic waits for a subscription reset. Invalid nonempty values also disable them.

Use whole seconds or append `s`, `m` or `h`. The maximum is `720h`. See
[provider recovery](../reference/cluster/graph.md#provider-recovery) for harness coverage
and the effects of explicit node deadlines.

## Read-only context repositories

`contextRepositories` lists up to 16 extra repositories that agents can inspect and build against.
Each entry has a `repository` (GitHub `owner/name` or a credential-free HTTPS/SSH Git URL) and an
optional `branch`. The CLI reads this list from `--environment FILE` and resolves each branch to an
exact commit before submitting to a named target. An omitted branch uses the remote's default
branch. Duplicate repositories and the run's own source repository are rejected. Context repositories
must use the source repository's forge and be accessible with its existing source credential;
there is no separate context credential.

Targets clone full history before the startup hook. The clones live outside the workspace at
`$ZEROSHOT_CONTEXT/<repository path>`: for example, `$ZEROSHOT_CONTEXT/acme/shared-library`.
Startup and every agent receive `ZEROSHOT_CONTEXT`; private agent guidance also lists the paths and
pinned commits. Status, list and history retain the ordered pins as `contextSources` beside `source`.

When context repositories are requested, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_PARAMETERS`, and
`GIT_CONFIG_COUNT` overrides in variables or hook/node connections are rejected before preparation.
The target supplies exact-path Git trust for the supervisor-owned checkouts. Runs without context
repositories keep their existing Git settings.

These checkouts are readable but cannot be modified or pushed by agents or startup hooks. For
experiments, copy a repository into `$TMPDIR`, make the copy writable if your copy tool preserves
read-only permissions, and edit/build there. Keep experimental copies outside the workspace:
delivery commits the workspace, which still belongs to exactly one source repository. Copies have
no source credentials and cannot authenticate a push.

Context repositories are excluded from checkpoints. Every allocation, including a resume or
checkpoint restore, clones the original pinned commits again even if their branches have moved.
An unavailable repository or commit stops preparation with `context_checkout_unavailable` before
agents start. Cloning shares the existing preparation deadline. A host-selected default environment
that lists context repositories also requires matching client pins; the target never resolves
mutable branch tips on the client's behalf. Context repositories require a Docker target.
Runs without context repositories receive no `ZEROSHOT_CONTEXT`.

## Local scripts and services

On Linux and macOS, pass a JSON file with `--environment FILE` to a local run. In every attempt,
zeroshot runs `setup` and then `startup` in the final checkout. Both run as the invoking user
before the graph starts. Hooks receive the local shell's
basic environment, public `variables`, declared hook `connections`, and `ZEROSHOT_RUN_ID`.
Install harness prerequisites before submitting the run. Each preparation script has 15 minutes
within the run's preparation budget.

Start native background services in `startup` and wait for readiness before the script exits.
The service processes belong to the run and survive agent steps. Keep them in the startup
process tree. Run cleanup stops them after the optional `teardown` script.

`teardown` runs once per attempt after environment preparation begins, locally and on Docker
targets of this release or newer. It runs after success, setup or startup failure, graph failure,
force-stop, and suspension. It gets a separate 60-second deadline; a failure is reported in the run
logs and keeps the original result.
A controller crash or machine loss can interrupt cleanup. On resume, the new execution reuses the
saved scripts under the same run ID and runs setup and startup again in the retained
workspace. Startup must tolerate the files an earlier attempt prepared.

Docker Compose resources belong to the Docker daemon. To clean up a disposable stack, use the same
per-run project name in both hooks:

```json
{
  "startup": "docker compose --project-name \"zs-$ZEROSHOT_RUN_ID\" up --detach --wait",
  "teardown": "docker compose --project-name \"zs-$ZEROSHOT_RUN_ID\" down --remove-orphans --volumes"
}
```

Use the same Compose file and settings in both hooks. Use project-scoped volumes for this example.
`$ZEROSHOT_RUN_ID` stays the same through recovery and restart, so these hooks reuse the same Compose
project. If teardown was interrupted, its containers and volumes can still exist. Make startup and
cleanup idempotent; run the matching `down --remove-orphans --volumes` command before startup when
the stack requires empty volumes. Use distinct host ports when independent runs publish ports.

## Example: pinned Node and npm dependencies

For a repository with a committed `package-lock.json`, save this as `setup.sh`. It installs OS
packages and Node 22.22.3, verifies the archive against the release's SHA-256 checksums, and exposes
Node to every agent through `$ZEROSHOT_TOOLS/bin`:

```bash
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y --no-install-recommends jq sqlite3 xz-utils

case "$(uname -m)" in
  x86_64) arch=x64 ;;
  aarch64) arch=arm64 ;;
  *) echo 'Unsupported Node architecture' >&2; exit 1 ;;
esac
version=22.22.3
release="node-v$version-linux-$arch"
download=$(mktemp -d)
trap 'rm -rf "$download"' EXIT
curl -fsSL "https://nodejs.org/dist/v$version/$release.tar.xz" -o "$download/$release.tar.xz"
curl -fsSL "https://nodejs.org/dist/v$version/SHASUMS256.txt" -o "$download/SHASUMS256.txt"
(cd "$download" && sha256sum --check --ignore-missing SHASUMS256.txt)
tar -xJf "$download/$release.tar.xz" -C "$ZEROSHOT_TOOLS"
for tool in node npm npx; do
  ln -sfn "../$release/bin/$tool" "$ZEROSHOT_TOOLS/bin/$tool"
done
node --version
```

Save the workspace preparation as `startup.sh`. `npm ci` rebuilds `node_modules` from the lockfile,
so it is safe to run again over existing files in each attempt:

```bash
set -euo pipefail
test "$(node --version)" = v22.22.3
npm ci --no-audit --no-fund
```

On your machine, use `jq` to embed both scripts in a flat environment file, then submit it with
your existing profile, task input file, and target:

```bash
jq -n --rawfile setup setup.sh --rawfile startup startup.sh \
  '{setup: $setup, startup: $startup, variables: {CI: "true"}}' > environment.json
zeroshot run --profile my-profile --target my-target \
  --environment environment.json --title "Fix the failing test" --input input.json
```

The file contains `setup` and `startup` directly; an inline run API request puts the same object
in `submission.environment`, beside `submission.runtime`. Setup cannot read repository files because
checkout has not happened yet. Startup can invoke a checked-in script, for example
`bash .zeroshot/startup.sh`.

## Lifecycle and installation conventions

Submission returns after admission and durable acceptance. While the run is `admitted`, setup runs
as root before source checkout or workspace restoration. Startup then runs as the workspace user,
with the checkout as its current directory. The graph starts only after both succeed. Watch run
logs for phase progress and command output. Nonzero exits become `environment_setup_failed` or
`environment_startup_failed`; a preparation deadline becomes `environment_preparation_timeout`.
These stop the run without using any graph repair attempts. Force-stop works during preparation
and waits for process cleanup before recording its terminal result.

Each hook uses Bash with `errexit` and `pipefail` and has fifteen minutes, inside one thirty-minute
preparation budget. Install OS packages in setup. Install shared executable tools under
`$ZEROSHOT_TOOLS/bin`, which is on the PATH of every hook and agent, and project dependencies in
the workspace. Shell exports affect only that hook; use `variables` for later commands. The
platform's harness Node interpreter remains separate from a project-installed Node version. Setup,
startup, and agent sessions have separate home directories; use `$ZEROSHOT_TOOLS` for tools shared
across them.

Workers and reviewers share files, ignored dependencies, generated output, and services. Startup
can start a background service; its process belongs to the run and survives individual agent
executions. Wait for required services to be ready before startup exits; the runtime does not infer
their health. Setup is for installation: start services from startup. Do not daemonize processes or
start root services in setup. Setup cancellation cleans up its shell process group; a root script
can escape that group, so this is not containment for untrusted root code. The target images
suppress Debian package service autostart. Parallel graph branches share mutable state, so scripts
and graphs must coordinate concurrent writes.

Hooks receive `ZEROSHOT_RUN_ID`, the original run ID retained through recovery and restart. On Docker targets of this release or
newer, teardown runs as the workspace user in the workspace after agents stop, with the variables,
hook connections and `ZEROSHOT_*` values that startup received. It lacks `ZEROSHOT_INPUTS` and
`ZEROSHOT_CONTEXT` when startup never began. Credentials are not fetched again. Its own process
tree stops when it exits. Zeroshot Platform and older target images refuse `teardown` for now.

Setup prepares the execution environment before recovery. Recovery reuses prepared workspace and
mutable-input bytes, then runs startup again, so services come back in every attempt. Startup must
tolerate files and inputs an earlier attempt prepared. Checkpoint and suspended
continuations restore supported node-instance agent conversations. Root restart starts new
conversations. Running services, Docker images or volumes, and database transactions are not restored.
A background process may change files while a checkpoint is captured; use application-managed
exports for consistent database recovery.

A direct Docker target is an operator-trusted container. Root setup changes that container's OS,
including for other runs it hosts. Use separate disposable target containers for independent OS
requirements. The target must have a writable root for package installation. Docker commands need
an operator-provided daemon endpoint. Detached Docker containers belong to that daemon and are not
terminated by the target's process cleanup. Direct target operators or scripts must manage their
names, reuse, and removal. When the daemon runs inside a disposable run machine, destroying that
machine removes its Docker resources. A `teardown` script can remove what startup created.

When a run accepts explicit filepath inputs, startup hooks and node processes receive
`ZEROSHOT_INPUTS`, the run-owned input location outside the working folder. The input JSON contains
the individual file/folder paths. Startup may prepare these copies; checkpoints retain changes and
recovery keeps their current bytes unless file discard is explicit. Input copies follow recovery
lifetime independently of workspace placement and published outputs.
