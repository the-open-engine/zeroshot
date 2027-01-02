# Zeroshot target Helm chart

By default, one pod runs one job at a time. For concurrent Git runs with a fresh pod per
attempt and optional durable recovery, see [Kubernetes workers](kubernetes.md). Either
backend can serve direct clients or connect to a gateway as one outbound runner.

The following instructions use the default backend on Linux amd64. Use a writable volume with POSIX ownership
and permissions, and a namespace that allows root containers. The target starts as root to launch
isolated worker UIDs.

```sh
helm upgrade --install zeroshot-target \
  oci://ghcr.io/the-open-engine/charts/zeroshot-target \
  --namespace zeroshot --create-namespace --wait
kubectl --namespace zeroshot port-forward service/zeroshot-target 8080:8080
```

Pass `--version X.Y.Z` to pin the chart and matching image. To test the source chart, replace the
OCI URL with `./charts/zeroshot-target`. To deploy a rebuilt image, set `image.tag` and, if needed,
`image.repository`. A custom release name must start with a lowercase letter and contain only
lowercase letters, digits and hyphens.

Keep the port forward open. In a second terminal, use a matching CLI release to register the target.

```sh
zeroshot target add kubernetes --url http://127.0.0.1:8080 --direct
zeroshot list --target kubernetes
```

Use `--target kubernetes` for runs and observation. Open `http://127.0.0.1:8080/ui/` for profiles
and run history. [Source and credentials](../../docs/concepts/targets.md#source-and-delivery-credentials)

To use one shared ChatGPT account, follow the
[direct target sign-in and runtime instructions](../../docs/concepts/targets.md#direct-chatgpt).
Sign in only on a target with trusted users and workloads. Setup scripts run as root and can read the login.

## Access and storage

Any workload that can reach the ClusterIP Service can submit runs. Restrict access with network
policy or use a trusted cluster. Behind an authenticated proxy, restrict direct Service access,
preserve the client-facing `Host` and forward WebSocket upgrades on `/native-v2/oecp`. Set
`publicOrigin` to the browser's exact origin when changing the forwarded port or using HTTPS.

Override `image.tag`, `resources`, `storage.size` or `storage.storageClassName` with `-f values.yaml`.
Quote image tags. By default the chart uses its `appVersion` and the cluster's default storage class.
An existing claim's class is fixed. It can grow if the storage class supports expansion.

Use `providerRetryTimeout` for temporary outages (default `5m`) and `subscriptionWaitTimeout`
for verified subscription resets (default `24h`). Set `--set subscriptionWaitTimeout=0` to
disable long waits. A waiting agent retains its execution slot in this pod.
[Provider recovery](../../docs/reference/cluster/graph.md#provider-recovery)

Replacing the pod marks interrupted runs as lost. Recover with `zeroshot resume RUN_ID --target
kubernetes` when a checkpoint is available. Helm retains the claim on uninstall. To reuse profiles
and history, run `helm uninstall zeroshot-target --namespace zeroshot --cascade foreground --wait`,
then reinstall with the same release name, namespace and storage values.

For Docker workloads, provide a daemon reachable by the worker UID. Compose bind mounts need the
same absolute path on the daemon host. [Docker access](../../docker/zeroshot-target/README.md#environment-scripts-and-docker)

## Outbound runner

For a fresh release put the one-use enrollment code under the key `code` in a Secret.
Set `RUNNER_ORIGIN` to the URL after `--connect` in the registration command.
The chart mounts the file read-only and keeps the registration and workload state on the PVC.
Outbound mode omits the direct Service and HTTP probes.

```sh
kubectl create secret generic runner-enrollment --from-file=code=./enroll.code
helm upgrade --install runner oci://ghcr.io/the-open-engine/charts/zeroshot-target \
  --set-string runner.connect="${RUNNER_ORIGIN:?}" \
  --set runner.enrollmentSecret=runner-enrollment
```

To withhold optional features, set `runner.disableCapabilities` to a list containing any of
`native-login`, `checkpoints`, `history`, `memory`, `connections`, `upstream-proxy` or `managed-mcp`.
Disabling the upstream proxy also disables managed MCP. For example, use
`--set 'runner.disableCapabilities[0]=memory'`. To hide an individual login use
`--set 'runner.hideProviders[0]=codex/openai'`. These options only reduce advertised support.
The contained runner does not offer arbitrary named connections.

The runner advertises one artifact destination for every job. With the default
`runner.artifactStorage=runner`, reserve space on the coordinator volume for
published files, including files from workers that have stopped. Choose
`platform` for verified upstream imports or `disabled` to decline workloads
requiring publication. A change applies to new placements. Download any
runner-held files you need before rotating credentials or deleting the volume.

For a shared ChatGPT subscription, run `kubectl exec -it deployment/runner -- codex login --device-auth`.
Setup scripts can read the login on the PVC. Only accept trusted work.

After the first connection, while idle, repeat the upgrade with `--set-string runner.enrollmentSecret=""`
in place of the Secret name. Keep `runner.connect` and the same PVC. Then delete the one-use Secret.
Reconnecting advertises any Codex login as `codex/openai`. Leave the profile’s provider credential
unset to use it. [Runner lifecycle](../../docs/reference/target-runtime.md#register-an-outbound-runner)

### Rotate a runner identity

Drain the runner. Create a replacement enrollment code for the same registration and put it
under the key `code` in a new Kubernetes Secret. Upgrade the release with the same storage
and origin, setting `runner.enrollmentSecret` to the new Secret name and `runner.rotate=true`.
Once it reconnects, upgrade again with `runner.rotate=false` and `runner.enrollmentSecret=""`.
Delete the spent Secret. Leaving rotation enabled would retry a single-use code at restart.

To advertise optional scheduling metadata, use e.g.
`--set-string runner.labels.zone=eu-1 --set runner.gpuCount=1`.
The values are public. Keep secrets out of labels. A GPU declaration does not allocate
devices. Configure device access in the pod's resources and verify availability first.
