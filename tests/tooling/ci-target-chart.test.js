'use strict';

const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const { test } = require('node:test');
const yaml = require('js-yaml');

const chart = 'charts/zeroshot-target';
const skip = !process.env.GITHUB_ACTIONS && spawnSync('helm', ['version']).error?.code === 'ENOENT';
const workers = { backend: 'kubernetes', kubernetes: { namespace: 'workers' } };
const outbound = { connect: 'https://gateway.example.org', enrollmentSecret: 'enrollment' };

function render(values, version = '1.30.0') {
  const result = spawnSync(
    'helm',
    ['template', 'example', chart, '--namespace', 'control', '--kube-version', version, '-f', '-'],
    { encoding: 'utf8', input: JSON.stringify(values) }
  );
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(result.stderr);
  const objects = yaml.loadAll(result.stdout);
  assert.equal(new Set(objects.map((item) => item.kind)).size, objects.length);
  return Object.fromEntries(objects.map((item) => [item.kind, item]));
}

function config(objects) {
  const raw = objects.ConfigMap.data['config.json'];
  const template = objects.Deployment.spec.template;
  assert.equal(
    template.metadata.annotations['checksum/kubernetes-config'],
    createHash('sha256').update(raw).digest('hex')
  );
  const pod = template.spec;
  assert.equal(pod.automountServiceAccountToken, true);
  assert.equal(pod.serviceAccountName, objects.ServiceAccount.metadata.name);
  const target = pod.containers[0];
  assert.deepEqual(target.args.slice(0, 3), ['--kubernetes-coordinator', 'target', 'serve']);
  const volume = pod.volumes.find(
    (item) => item.configMap?.name === objects.ConfigMap.metadata.name
  );
  const mount = target.volumeMounts.find((item) => item.name === volume.name);
  assert.equal(mount.readOnly, true);
  assert.ok(
    target.env.some(
      ({ name, value }) =>
        name === 'ZEROSHOT_KUBERNETES_CONFIG' && value === mount.mountPath + '/config.json'
    )
  );
  const config = JSON.parse(raw);
  assert.equal(config.image, target.image);
  return config;
}

test(
  'default direct and outbound installs retain single-pod behavior and no Kubernetes privileges',
  { skip },
  () => {
    for (const runner of [{}, outbound]) {
      const objects = render({ runner });
      const expected = ['Deployment', 'PersistentVolumeClaim'];
      if (!runner.connect) expected.push('Service');
      assert.deepEqual(Object.keys(objects).sort(), expected);
      assert.equal(objects.Deployment.spec.strategy.type, 'Recreate');
      assert.equal(
        objects.PersistentVolumeClaim.metadata.annotations['helm.sh/resource-policy'],
        'keep'
      );
      const pod = objects.Deployment.spec.template.spec;
      assert.equal(pod.automountServiceAccountToken, false);
      assert.deepEqual(pod.containers[0].args.slice(0, 2), ['target', 'serve']);
      assert.equal(pod.serviceAccountName, undefined);
      assert.ok(!pod.containers[0].env.some(({ name }) => name === 'ZEROSHOT_KUBERNETES_CONFIG'));
      if (runner.connect) {
        assert.equal(
          pod.volumes.find((item) => item.name === 'enrollment').secret.secretName,
          runner.enrollmentSecret
        );
        assert.ok(pod.containers[0].args.includes(runner.connect));
      } else {
        assert.deepEqual(
          objects.Service.spec.selector,
          objects.Deployment.spec.selector.matchLabels
        );
        assert.equal(objects.Service.spec.ports[0].port, 8080);
      }
    }
  }
);

test('workers use a dedicated namespace, matching image and separate claims', { skip }, () => {
  const objects = render({ execution: workers, image: { tag: 'dev' } });
  const worker = config(objects);
  assert.equal(worker.namespace, 'workers');
  assert.equal(worker.coordinatorNamespace, 'control');
  assert.equal(worker.instance, 'example');
  assert.equal(worker.maxConcurrentRuns, 1);
  assert.equal(worker.upstreamProxy, false);
  // Helm may omit the null value. Both forms select the cluster default.
  const { storageClassName = null, ...checkpoints } = worker.checkpoints;
  assert.equal(storageClassName, null);
  assert.deepEqual(checkpoints, { enabled: true, size: '20Gi', accessMode: 'ReadWriteOnce' });
  assert.deepEqual(worker.podTemplate.spec.containers[0].resources.requests, {
    cpu: '1',
    memory: '2Gi',
  });
  assert.equal(objects.Service.spec.selector['app.kubernetes.io/name'], 'zeroshot-target');
  assert.equal(objects.NetworkPolicy, undefined);
  assert.equal(objects.Role.metadata.namespace, 'workers');
  assert.equal(objects.RoleBinding.metadata.namespace, 'workers');
  assert.deepEqual(objects.RoleBinding.subjects, [
    { kind: 'ServiceAccount', namespace: 'control', name: objects.ServiceAccount.metadata.name },
  ]);
  assert.equal(objects.RoleBinding.roleRef.name, objects.Role.metadata.name);
  assert.deepEqual(objects.Role.rules, [
    { apiGroups: [''], resources: ['pods'], verbs: ['get', 'create', 'patch', 'delete'] },
    {
      apiGroups: [''],
      resources: ['secrets', 'persistentvolumeclaims'],
      verbs: ['get', 'create', 'delete'],
    },
  ]);
});

test(
  'a named PodTemplate gets read-only access by name and an optional private outbound relay',
  { skip },
  () => {
    const podTemplateRef = { name: 'restricted-build' };
    const execution = {
      ...workers,
      maxConcurrentRuns: 4,
      kubernetes: { ...workers.kubernetes, podTemplateRef },
    };
    const plain = render({ runner: outbound, execution });
    assert.equal(plain.Service, undefined);
    const objects = render({
      runner: { ...outbound, upstreamProxy: true },
      execution,
      checkpoints: { storageClassName: 'fast', accessMode: 'ReadWriteOncePod' },
    });
    const worker = config(objects);
    assert.equal(worker.maxConcurrentRuns, 4);
    assert.equal(worker.podTemplate, undefined);
    assert.deepEqual(worker.podTemplateRef, podTemplateRef);
    assert.equal(worker.checkpoints.accessMode, 'ReadWriteOncePod');
    assert.equal(worker.checkpoints.storageClassName, 'fast');
    assert.equal(objects.PodTemplate, undefined);
    assert.deepEqual(objects.Role.rules.at(-1), {
      apiGroups: [''],
      resources: ['podtemplates'],
      resourceNames: [podTemplateRef.name],
      verbs: ['get'],
    });
    assert.equal(worker.upstreamProxy, true);
    assert.equal(objects.Service.metadata.name, 'example-relay');
    assert.equal(objects.Service.spec.type, 'ClusterIP');
    assert.deepEqual(objects.Service.spec.selector, objects.Deployment.spec.selector.matchLabels);
    assert.deepEqual(objects.Service.spec.ports, [{ name: 'relay', port: 8083 }]);
  }
);

test('an inline PodTemplate passes through without a PodTemplate grant', { skip }, () => {
  const podTemplate = {
    metadata: { labels: { zone: 'sandbox' } },
    spec: {
      containers: [{ name: 'target', resources: { requests: { cpu: '2', memory: '4Gi' } } }],
    },
  };
  const objects = render({
    execution: { ...workers, kubernetes: { ...workers.kubernetes, podTemplate } },
    checkpoints: { enabled: false },
  });
  const worker = config(objects);
  assert.deepEqual(worker.podTemplate, podTemplate);
  assert.equal(worker.checkpoints.enabled, false);
  assert.ok(objects.Role.rules.every((rule) => !rule.resources.includes('podtemplates')));
});

test('chart rejects incompatible worker and relay settings', { skip }, () => {
  for (const execution of [
    { backend: 'unknown' },
    { maxConcurrentRuns: 2 },
    { backend: 'kubernetes' },
    { ...workers, maxConcurrentRuns: 0 },
    { ...workers, maxConcurrentRuns: 1.5 },
    { ...workers, maxConcurrentRuns: 32768 },
    { ...workers, kubernetes: { namespace: 'control' } },
    {
      ...workers,
      kubernetes: {
        namespace: 'workers',
        podTemplate: { spec: {} },
        podTemplateRef: { name: 'extra' },
      },
    },
  ])
    assert.throws(() => render({ execution }), /execution|worker settings/);
  assert.throws(() => render({ execution: workers }, '1.29.0'), /Kubernetes 1.30/);
  for (const runner of [{}, { ...outbound, disableCapabilities: ['upstream-proxy'] }]) {
    assert.throws(
      () => render({ execution: workers, runner: { ...runner, upstreamProxy: true } }),
      /runner.upstreamProxy/
    );
  }
});
