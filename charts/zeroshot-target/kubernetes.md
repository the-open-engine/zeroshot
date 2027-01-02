# Kubernetes workers

Set `execution.backend: kubernetes` to keep one coordinator and start one worker pod per Git
run. A resume starts a fresh pod on the original run's volume. The coordinator accepts
direct requests or connects to a gateway as one registered runner. Kubernetes schedules the
workers in either case. No cloud account, custom resource or cluster-wide controller is needed.

Use the [default backend](README.md) for shared target logins, local file libraries or persistent
memory. Kubernetes workers require a resolved Git source. Supply credentials with the request
or through the gateway's supported credential routes. For a trusted direct target, the
[CLI queue](../../docs/reference/target-runtime.md#queue-a-direct-submission-on-the-cli-machine)
can read saved local connection fields when a slot becomes available. Disable graph and repository memory in
the runtime. The workers do not inherit operator logins, enrollment credentials or the
coordinator's volume. Managed MCP is unavailable.

## Before installing

- Use Kubernetes 1.30 or later with pod scheduling gates, an enforcing network plugin and
  Linux amd64 nodes. Use the same release image for the coordinator and workers. The image
  starts as root and runs node processes under isolated UIDs. Setup scripts have root access
  inside the worker. Use trusted workloads and an admission policy compatible with this model.
  Pod Security **Restricted** is incompatible. Keep your existing security requirements.
- Use a dedicated worker namespace with no sensitive workloads or unrelated Secrets. The Helm
  installer needs rights to create a Role and RoleBinding there. The coordinator can get,
  create and delete pods, Secrets and PVCs, and patch pods in this namespace. It can read
  only the named PodTemplate when configured. Pod creation itself can confer indirect
  access to other resources in that namespace. Keep administrative access restricted.
- Require trusted final admission on pod creation and update. Preserve the
  `zeroshot.sh/bootstrap` scheduling gate until the coordinator validates the stored pod.
  Permit only the coordinator service account to release that gate. Prevent further
  changes to worker code, identity, mounts and credentials. The coordinator checks the
  admitted spec before releasing the gate. A webhook that removes the gate on creation
  defeats that check. Never grant worker accounts pod mutation or Secret access.
- Configure [network isolation](#network-isolation) before admitting work. The direct
  Service is unauthenticated. Any workload with access to it can submit work.
- Provide durable POSIX storage with working ownership and permissions. Size the coordinator
  claim for history, registration data and control state. Keep it private and backed up.
  Configure worker claims separately for workspaces and checkpoints.

## Install

Create the namespaces or use existing ones. The chart never creates or adopts a worker
namespace, NetworkPolicy or PodTemplate. This direct example assumes a private port
forward, the policy example below and an operator-managed PodTemplate. Replace the sample
image in [podtemplate.yaml](examples/podtemplate.yaml) with the exact image and tag in
the chart before applying it.

```sh
kubectl create namespace zeroshot
kubectl create namespace zeroshot-workers
kubectl apply -f charts/zeroshot-target/examples/networkpolicy.yaml
kubectl apply -f charts/zeroshot-target/examples/podtemplate.yaml
helm upgrade --install zeroshot-target ./charts/zeroshot-target \
  --namespace zeroshot --wait -f charts/zeroshot-target/examples/kubernetes.yaml
kubectl -n zeroshot port-forward service/zeroshot-target 8080:8080
```

[Register the direct target](README.md) in a second terminal. When using a packaged chart,
pin the chart version and matching image. To connect outbound instead, add the
[runner settings](README.md#outbound-runner) to the same values. Use a gateway that supports
the advertised capabilities. After enrollment, remove the one-use Secret from the release.

The example [values](examples/kubernetes.yaml) set two slots. The default is one and the
allowed range is 1–32767. A slot includes provisioning, execution and worker cleanup. A
direct submission while full returns `target.busy`. Use the same submission key to retry
an uncertain request. A gateway may also queue work or impose a lower limit. Size the
worker namespace quota for all concurrent pods and retained claims. The top-level
`resources` and `storage` apply to the coordinator.

## Reuse a PodTemplate

Use `execution.kubernetes.podTemplateRef.name` for a `v1/PodTemplate` in the worker
namespace. Put the labels, annotations and spec under `.template` in that object.
Set `restartPolicy: Never` explicitly because Kubernetes defaults to `Always`.
The coordinator reads the template at startup and before each new attempt, including
resume. If the effective template changes, review the change and roll out the coordinator
to refresh the advertised capacity. For image upgrades, create a second template with the
new image, then switch the reference and chart version together.

Alternatively, supply the template body inline. The image and restart policy can be omitted
here. For the chart default, omit both template settings. The default worker requests and
limits are one CPU and 2 GiB of memory and the worker inherits the chart's node selector.

```yaml
execution:
  backend: kubernetes
  maxConcurrentRuns: 2
  kubernetes:
    namespace: zeroshot-workers
    podTemplate:
      metadata:
        labels:
          security-zone: sandbox
      spec:
        nodeSelector:
          kubernetes.io/os: linux
          kubernetes.io/arch: amd64
        containers:
          - name: target
            resources:
              requests:
                cpu: '1'
                memory: 2Gi
              limits:
                cpu: '2'
                memory: 4Gi
```

The supported subset includes labels and annotations, `serviceAccountName`,
`runtimeClassName`, node selectors, affinity, tolerations, termination grace period,
compatible pod and container security contexts, and resource requests and limits.
Set CPU and memory requests on the single `target` container. Use whole CPUs or millicores
and integer memory quantities in bytes, Ki, Mi, Gi or Ti. Each worker needs at least one
CPU and 1 MiB. Size for the actual tools and repository. The coordinator reports the
worker requests as capacity.

Keep the standard scheduler and cluster DNS. Service links and API token automount are
disabled. Security settings must allow root startup and a writable filesystem. Runtime
default seccomp, disabling privilege escalation and dropping unneeded capabilities are
supported. Preserve the capabilities required by the worker to switch UIDs and manage
workspace ownership. Extra containers, host integration, privileged containers, added
capabilities, custom environment variables and mounts are refused. The coordinator owns
the image, command, bootstrap, storage, restart policy and identity, including
`zeroshot.sh/*` and the managed name, instance and component labels.

## Network isolation

Reuse existing NetworkPolicy selectors with labels from your PodTemplate. Worker pods
also have `app.kubernetes.io/name=zeroshot-worker`, `app.kubernetes.io/component=worker`
and `app.kubernetes.io/instance=<release>`. The coordinator has
`app.kubernetes.io/name=zeroshot-target` with the same instance label.

| Source                       | Destination                                   | Required access                                  |
| ---------------------------- | --------------------------------------------- | ------------------------------------------------ |
| Trusted direct clients       | Coordinator                                   | TCP 8080, or a private port forward              |
| Coordinator                  | Kubernetes API                                | HTTPS to your API endpoint                       |
| Coordinator                  | Worker pod IPs                                | TCP 8080 for private authenticated control       |
| Outbound coordinator         | Gateway                                       | HTTPS and WebSocket upgrades                     |
| Coordinator and workers      | Cluster DNS                                   | UDP/TCP 53 or the cluster's DNS configuration    |
| Workers                      | Approved Git, provider and setup destinations | Required HTTPS or SSH ports                      |
| Workers using gateway grants | Coordinator relay                             | TCP 8083, only with `runner.upstreamProxy: true` |

[networkpolicy.yaml](examples/networkpolicy.yaml) limits direct ingress, permits only
coordinator-to-worker control and allows worker egress to cluster DNS and a test Git
server. Adapt the selectors and destinations for your own cluster. Review all existing
rules. Kubernetes combines matching allow rules, and a policy object alone does not prove
that the network plugin enforces it. Verify a permitted checkout, a denied destination,
blocked worker-to-worker traffic and blocked worker access to direct submission. The chart
does not install any policy automatically.

For outbound mode, `runner.upstreamProxy: true` explicitly allows the gateway to reach
approved destinations on a worker's behalf. These connections leave through the gateway
and may reach services the worker cannot reach directly. Allow worker egress and
coordinator ingress on TCP 8083 to the private `<release>-relay` Service only when
you accept that trust boundary. Ordinary egress still leaves from the worker. The
default is off. Do not expose the relay publicly.

## Registered waits and requests

Set `checkpoints.enabled: true` and keep `workspaceCheckpoints` enabled on the run.
A registered runner can then suspend on a timer, a question or a private inbox wait.
For a parent that starts children with `--requests invoker`, enable
`runner.upstreamProxy: true` and allow authenticated Platform CLI access in the
environment. Start the child with `--detach` so that the parent can reach its inbox
and release its slot.

Once all branches are waiting, the coordinator mirrors the checkpoint and stops
the pod. The slot becomes available after worker cleanup. The gateway retains
decisions while the run is suspended. It sends them to a fresh worker on the
same claim and authorizes execution after the worker records them. Each worker
gets its own credentials. A coordinator restart interrupts a worker using the
relay, while a suspended run can still wake with a fresh grant.

The coordinator retains a suspended claim for up to 168 hours from suspension.
If the claim or workspace is gone at wake time, the gateway reports the loss.
Answering a request does not extend retention. Size the coordinator volume for
[runner-held artifacts](README.md#outbound-runner) in addition to history.

## Recovery and maintenance

Each durable run has one claim. Configure `checkpoints.size` (default 20Gi),
`checkpoints.storageClassName` (cluster default when unset) and `checkpoints.accessMode`.
Use `ReadWriteOncePod` if the driver supports it. The default `ReadWriteOnce` permits
multiple pods on a node, so restrict claim mounting to the owning worker. A
`WaitForFirstConsumer` claim can stay Pending until its worker is scheduled.
Provisioning failures do not silently switch to scratch space. For scratch work set
`workspaceCheckpoints: false` in the runtime. Setting `checkpoints.enabled: false`
disables durable runs for the installation. Scratch runs have no recoverable workspace.

On success the coordinator releases the worker claim after recording the terminal result
and stopping the worker. Failed runs retain their claim for 168 hours from failure.
Resume an eligible run with `zeroshot resume RUN_ID --target kubernetes` using the name
you registered. Omit the checkpoint selection to continue from the latest eligible
entry with current files. Recovery uses the same target, run ID and claim. Listing runs
does not extend the retention window. Claim deletion follows the storage class reclaim
policy. A retained persistent volume may require separate administrator cleanup.

Inspect `kubectl -n zeroshot logs deployment/zeroshot-target` and
`kubectl -n zeroshot-workers get pods,pvc` for preparation failures or delayed cleanup.
Investigate scheduling, quota, storage events and node health. Avoid force-deleting pods,
removing finalizers or reattaching storage when a previous writer may still be alive.

Before changing storage, switching backends, uninstalling or rolling back, stop new
submissions, drain active work, resolve retained workspaces and confirm worker cleanup.
Back up the coordinator claim. Older releases cannot interpret live Kubernetes state.
Switching between local and Kubernetes execution requires a fresh coordinator claim.
For a compatible reinstall use the same release name, namespaces, storage and backend.
Helm retains the coordinator claim on uninstall. Worker cleanup and expiry require an
active coordinator.

## Repeat the kind smoke test

Use a disposable, policy-enforcing IPv4 kind cluster with a default dynamic provisioner,
the matching target image loaded on each node, Node.js 24 and kubectl. Follow the install
above with the example names and two slots. Keep the port forward running. From the
repository root run

```sh
node tests/tooling/smoke-kubernetes.js http://127.0.0.1:8080 zeroshot zeroshot-target
```

The test creates a temporary HTTPS Git server, submits two script runs, retries a
submission and checks that a third is refused. It checks network isolation, verifies
that default resume preserves a file across different pods on the same claim and waits
for both successful workspaces and bootstrap Secrets to be removed. No provider account
is needed. The test needs administrator access to create and inspect its fixture and
execute checks inside workers. These permissions are separate from the coordinator role.
