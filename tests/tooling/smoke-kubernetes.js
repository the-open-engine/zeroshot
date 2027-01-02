'use strict';

// Run against an idle, two-slot Helm install in a disposable kind cluster.
// See charts/zeroshot-target/kubernetes.md. No cloud or provider credentials.
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { randomUUID } = require('node:crypto');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { connect, submission, terminal, until } = require('./smoke-environment');

const [origin, namespace, release] = process.argv.slice(2);
const kubectl = (...args) =>
  execFileSync('kubectl', args, { encoding: 'utf8', timeout: 35_000 }).trim();
const fixtureName = 'git-' + randomUUID();
const workerSelector =
  'app.kubernetes.io/name=zeroshot-worker,app.kubernetes.io/instance=' + release;

function fixture(workers, image) {
  const script = readFileSync(join(__dirname, 'fixtures/kubernetes-git.sh'), 'utf8');
  workers(
    'run',
    fixtureName,
    '--image=' + image,
    '--restart=Never',
    '--labels=fixture=git',
    '--overrides={"spec":{"automountServiceAccountToken":false}}',
    '--command',
    '--',
    'sh',
    '-ec',
    script
  );
  workers('wait', '--for=condition=Ready', 'pod/' + fixtureName, '--timeout=30s');
  const ip = workers('get', 'pod', fixtureName, '-o', 'jsonpath={.status.podIP}');
  const data = workers(
    'exec',
    fixtureName,
    '--',
    'sh',
    '-ec',
    'until test -s /tmp/revision; do sleep 1; done; cat /tmp/revision /tmp/fixture.crt'
  );
  const [revision, ...cert] = data.split('\n');
  assert.match(revision, /^[0-9a-f]{40}$/);
  return { revision, url: 'https://' + ip + ':8443/fixture.git', certificate: cert.join('\n') };
}

function request(source, failFirst) {
  const work = {
    kind: 'step',
    name: 'work',
    worker: 'test.work@1',
    input: { kind: 'null' },
    output: { kind: 'null' },
    attempts: 1,
    inputBindings: [],
    writeBindings: [],
  };
  const root = {
    kind: 'seq',
    name: 'root',
    state: { kind: 'null' },
    promotedStatePaths: [],
    children: [work, { kind: 'succeed', name: 'done', output: { kind: 'null' }, bindings: [] }],
  };
  const setup = [
    "cat > /usr/local/share/ca-certificates/git-fixture.crt <<'CERT'",
    source.certificate,
    'CERT',
    '/usr/sbin/update-ca-certificates',
  ].join('\n');
  const run = submission(source.revision, { setup }, root);
  const program = [
    'test "$(cat)" = null',
    'test "$(cat hello)" = fixture',
    'test "$(id -u)" != 0',
    'test ! -e /var/run/secrets/kubernetes.io/serviceaccount/token',
    'for i in $(seq 90); do test ! -f /tmp/release || break; sleep 1; done',
    'test -f /tmp/release',
    failFirst
      ? 'if test ! -f marker; then echo retained >marker; exit 23; fi; test "$(cat marker)" = retained'
      : 'test ! -f marker',
    'printf null',
  ].join('\n');
  Object.assign(run.submission, {
    title: 'Kubernetes checkpoint smoke',
    source: {
      repository: 'example/fixture',
      branch: 'main',
      revision: source.revision,
      remote: { url: source.url },
    },
    runtime: {
      harness: 'codex',
      provider: 'openai',
      workspaceCheckpoints: true,
      activeMemory: { repository: false, graph: false },
      globalAgents: { postmortem: { enabled: false } },
      nodes: { work: { kind: 'script', command: ['sh', '-ec', program] } },
    },
  });
  return run;
}

async function post(request, busy = false) {
  const response = await fetch(new URL('/native-v2/v6/run', origin), {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(request),
    signal: AbortSignal.timeout(busy ? 5000 : 190_000),
  });
  const result = await response.json();
  assert.equal(response.status, busy ? 409 : 200, JSON.stringify(result));
  if (busy) assert.equal(result.code, 'target.busy', JSON.stringify(result));
  else assert.equal(result.runId, request.runId);
}

function inventory(workers) {
  const objects = (kind) =>
    JSON.parse(workers('get', kind, '-l', workerSelector, '-o', 'json')).items;
  return {
    pods: () => objects('pods'),
    claims: () => objects('pvc'),
    clean: (count) =>
      !objects('pods').length &&
      objects('pvc').length === count &&
      workers('get', 'secrets', '-l', workerSelector, '-o', 'name') === '',
  };
}

async function livePods(state, count) {
  return until(
    () => {
      const pods = state.pods();
      if (pods.length !== count || pods.some((pod) => pod.status.phase !== 'Running')) return false;
      for (const pod of pods) {
        assert.equal(pod.spec.automountServiceAccountToken, false);
        assert.equal(pod.spec.restartPolicy, 'Never');
        assert.equal(pod.spec.containers.length, 1);
        assert.equal(pod.metadata.labels['security-zone'], 'sandbox');
      }
      return pods;
    },
    count + ' live worker pods',
    45_000
  );
}

function checkIsolation(workers, pair) {
  const coordinator = kubectl(
    '-n',
    namespace,
    'get',
    'service',
    release,
    '-o',
    'jsonpath={.spec.clusterIP}'
  );
  workers(
    'exec',
    pair[0].metadata.name,
    '--',
    'python3',
    '-c',
    [
      'import socket,sys',
      'with socket.create_connection(("127.0.0.1", 8080), timeout=2): pass',
      'for host in sys.argv[1:]:',
      '    try: socket.create_connection((host, 8080), timeout=2)',
      '    except OSError: continue',
      '    raise AssertionError("worker can reach " + host)',
    ].join('\n'),
    coordinator,
    pair[1].status.podIP
  );
}

async function exercise(client, workers, config) {
  const state = inventory(workers);
  assert.ok(state.clean(0), 'use a new, idle install');
  const source = fixture(workers, config.image);
  const failed = request(source, true);
  const success = request(source, false);
  const runId = failed.runId;
  process.stdout.write('Submitting ' + runId + ' and ' + success.runId + '\n');
  await Promise.all([post(failed), post(success)]);
  await post(failed);
  await post(request(source, false), true);
  const pair = await livePods(state, 2);
  checkIsolation(workers, pair);
  const claims = state.claims();
  assert.equal(claims.length, 2);
  assert.equal(
    new Set(pair.map((pod) => pod.spec.volumes[0].persistentVolumeClaim.claimName)).size,
    2
  );
  for (const pod of pair) workers('exec', pod.metadata.name, '--', 'touch', '/tmp/release');
  const first = await terminal(client, runId);
  const second = await terminal(client, success.runId);
  assert.equal(second.status.terminalResult.status, 'succeeded', JSON.stringify(second));
  assert.equal(first.status.terminalResult.status, 'failed', JSON.stringify(first));
  await until(() => state.clean(1), 'failed workspace retention and successful cleanup');
  // Terminal history may become visible before the worker has relinquished its claim.
  await until(
    async () => (await client.rpc('run/status', { runId })).workspaceRecovery?.recoverable,
    'failed workspace available for recovery'
  );
  const [retained] = state.claims();
  assert.ok(claims.some((item) => item.metadata.uid === retained.metadata.uid));
  const history = await client.rpc('run/checkpoints', { runId });
  assert.ok(history.checkpoints.length > 0, JSON.stringify(history));
  process.stdout.write('Resuming failed run on ' + retained.metadata.name + '\n');
  assert.deepEqual(await client.rpc('run/resume', { runId }), { runId });
  const [resumed] = await livePods(state, 1);
  assert.ok(pair.every((pod) => pod.metadata.uid !== resumed.metadata.uid));
  assert.equal(resumed.spec.volumes[0].persistentVolumeClaim.claimName, retained.metadata.name);
  assert.equal(state.claims()[0].metadata.uid, retained.metadata.uid);
  workers('exec', resumed.metadata.name, '--', 'touch', '/tmp/release');
  const result = await terminal(client, runId);
  assert.equal(result.status.terminalResult.status, 'succeeded', JSON.stringify(result));
  await until(() => state.clean(0), 'worker, Secret and PVC cleanup');
  const stopped = request(source, false);
  await post(stopped);
  await livePods(state, 1);
  const stop = () => client.rpc('run/force', { runId: stopped.runId });
  const receipt = await stop();
  assert.match(receipt.atCursor, /^r5\./);
  await client.rpc('run/logs', {
    runId: stopped.runId,
    fromCursor: receipt.atCursor,
    noFollow: true,
  });
  await until(() => state.clean(0), 'stopped worker cleanup');
  assert.deepEqual(await stop(), receipt);
  const { runs } = await client.rpc('run/list', {});
  for (const request of [success, failed])
    assert.equal(runs.filter((run) => run.runId === request.runId).length, 1);
  process.stdout.write('Kubernetes concurrency, idempotency, recovery and cleanup passed\n');
}

async function main() {
  assert.ok(origin && namespace && release, 'usage: smoke-kubernetes.js URL NAMESPACE RELEASE');
  assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
  assert.match(kubectl('config', 'current-context'), /^kind-/);
  const config = JSON.parse(
    kubectl('-n', namespace, 'get', 'configmap', release + '-executor', '-o', 'json')
  ).data;
  const settings = JSON.parse(config['config.json']);
  assert.equal(settings.maxConcurrentRuns, 2);
  const workers = (...args) => kubectl('-n', settings.namespace, ...args);
  const client = await connect(origin, 190_000);
  try {
    await exercise(client, workers, settings);
  } finally {
    client.close();
    workers('delete', 'pod', fixtureName, '--wait=false', '--ignore-not-found');
  }
}

main().catch((error) => {
  process.stderr.write(error.stack + '\n');
  process.exitCode = 1;
});
