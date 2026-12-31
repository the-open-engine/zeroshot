# Zeroshot target image

`ghcr.io/the-open-engine/zeroshot-target` runs the native Zeroshot server with the core harness
adapters and their pinned CLIs. [Supported harnesses](../../docs/project/harness-adapters.md)

## Connect an outbound runner

Save the one-use code in a private file named `enroll.code`. Set `RUNNER_ORIGIN` to the URL
after `--connect` in the registration command. Use a new volume for this registration.
The image runs the contained executor and needs no published ports.

```sh
docker run --detach --restart unless-stopped --name zeroshot-runner \
  -v zeroshot-runner:/var/lib/zeroshot \
  -v "$PWD/enroll.code:/run/enroll.code:ro" \
  ghcr.io/the-open-engine/zeroshot-target:latest \
  target serve --connect "${RUNNER_ORIGIN:?}" --contained \
  --enrollment-file /run/enroll.code --storage /var/lib/zeroshot/native-v2
```

For a shared ChatGPT subscription, run `docker exec -it zeroshot-runner codex login --device-auth`.
Keep the volume private. It holds the runner token, local history, snapshots and any Codex login.
Setup scripts run as root and can read the login.

After enrollment, while idle, stop and remove the container. Repeat the command without the
`enroll.code` mount or `--enrollment-file /run/enroll.code`, keeping the same volume. Delete
the spent code. Reconnecting advertises the login as `codex/openai`. Leave the profile’s
provider credential unset to use it.
[Runner lifecycle](../../docs/reference/target-runtime.md#register-an-outbound-runner)

## Run

Direct targets accept unauthenticated requests. Bind to loopback, as below, or restrict the port
to a trusted network.

```bash
docker run --detach --restart unless-stopped --name zeroshot-target \
  -p 127.0.0.1:8080:8080 \
  -v zeroshot-data:/var/lib/zeroshot \
  ghcr.io/the-open-engine/zeroshot-target:latest

zeroshot target add local --url http://127.0.0.1:8080 --direct
zeroshot profile list --target local
```

Open `http://127.0.0.1:8080/ui/` for profiles and run history. The standalone UI and CLI use the
same persistent catalog and default. Omitted scope, `--scope user` and `--scope org` all address
that catalog. Use `zeroshot profile --help` for editing commands.

Git-backed runs use the exact remote revision. Local uncommitted changes stay on the client.
A managed file workspace needs no Git source. [File workspaces](../../docs/concepts/execution.md#file-workspaces) ·
[Source and delivery credentials](../../docs/concepts/targets.md#source-and-delivery-credentials)

Closing the browser leaves runs active. After Docker restarts the container, interrupted runs
appear as lost. Use `zeroshot resume RUN_ID --target local` when recovery data exists. After a
manual stop, use `docker start zeroshot-target`. Mount the same `zeroshot-data` volume when replacing
the container to retain profiles and run history.

When the browser uses a different port or an authenticated HTTPS proxy, set `--public-origin` to
its exact origin. A proxy must forward WebSocket upgrades on `/native-v2/oecp`.

```bash
docker run --detach --restart unless-stopped --name zeroshot-target \
  -p 127.0.0.1:8185:8080 -v zeroshot-data:/var/lib/zeroshot \
  ghcr.io/the-open-engine/zeroshot-target:latest \
  target serve --listen 0.0.0.0:8080 --public-origin http://127.0.0.1:8185 \
  --storage /var/lib/zeroshot/native-v2
```

To use one shared ChatGPT account, follow the
[direct target sign-in and runtime instructions](../../docs/concepts/targets.md#direct-chatgpt).
Sign in only on a target with trusted users and workloads. Setup scripts run as root and can read the login.

## Run on Kubernetes

Use the [Zeroshot target Helm chart](../../charts/zeroshot-target/README.md).

## Environment scripts and Docker

Pass `--environment FILE` when submitting a run. Setup runs as root before checkout and affects all
runs in that container. Use separate targets for incompatible OS packages. Keep services in startup,
which runs as the workspace user after checkout or recovery. Both hooks run again on resume.
Install shared executables in `$ZEROSHOT_TOOLS/bin` and repository dependencies in the workspace.
Set `variables` for values that later hooks or agents need. [Hook lifecycle and example](../../docs/guides/runtime-environments.md#example-pinned-node-and-npm-dependencies)

For a Git-backed run, use `contextRepositories` to give agents read-only checkouts of other
repositories on the same forge. [Context repository setup](../../docs/guides/runtime-environments.md#read-only-context-repositories)

The image includes Docker CLI, Buildx and Compose. Supply a daemon reachable by the workspace UID.
A mounted socket grants control over its host, so use a dedicated or disposable daemon. For bind
mounts, the daemon must see the workspace at the same absolute path. Detached containers outlive
the run. Manage their names, reuse and cleanup with the daemon.

## Build

From the repository root, build the server and its embedded UI together.

```bash
docker build --pull -f docker/zeroshot-target/Dockerfile -t zeroshot-target:dev .
```

The Debian Trixie image includes Node.js 24, npm, Python 3.12, Rust 1.97, C/C++ build tools,
OpenSSL and libffi headers, GitHub CLI and OpenSSH. Node-based harnesses use their pinned
interpreter under `/opt/zeroshot`, independently of the project's `PATH`. `agy` is standalone.
The shared Rust toolchain is read-only. A worker can supply its own `RUSTUP_HOME` or `~/.rustup`;
Cargo caches default to the worker's home. [Dockerfile](Dockerfile) · [Release workflow](../../.github/workflows/release.yml)
