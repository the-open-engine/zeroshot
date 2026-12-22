import test from 'node:test';
import assert from 'node:assert/strict';
import {
  assertDocument,
  addNode,
  connectAfter,
  removeNode,
  replaceNode,
  reorder,
  replaceBody,
  wrapBody,
  uniqueName,
  type Document,
  newAgentBinding,
} from './domain';
const node = (name: string) => ({
  kind: 'step',
  name,
  instructions: 'Mention worker literally; do not rename this prose.',
  input: { kind: 'null' },
  output: { kind: 'null' },
  inputBindings: [],
  writeBindings: [],
  attempts: 1,
  worker: 'agent@1',
});
function fixture(): Document {
  return {
    name: 'test',
    graph: {
      profile: 'full',
      initialInput: { kind: 'null' },
      policy: {},
      root: {
        kind: 'seq',
        name: 'root',
        state: { kind: 'null' },
        children: [
          node('worker'),
          {
            ...node('review'),
            writeBindings: [{ value: { node: 'worker', channel: 'out', path: [] }, target: [] }],
          },
          {
            kind: 'choice',
            name: 'route',
            branches: [
              {
                when: { kind: 'in', value: { name: 'worker', source: 'error' }, labels: ['crash'] },
                node: { kind: 'fail', name: 'failed', reason: 'failed' },
              },
            ],
            otherwise: { kind: 'succeed', name: 'done', output: { kind: 'null' }, bindings: [] },
          },
        ],
        promotedStatePaths: [],
      },
    },
    runtime: {
      harness: 'codex',
      provider: 'openai',
      size: 'small',
      nodes: {
        worker: { kind: 'agent', model: 'opaque/model' },
        review: { kind: 'agent', model: 'another' },
      },
    },
  };
}
test('rename carries runtime and structured references, but never rewrites prompt text', () => {
  const d = fixture();
  d.runtime.globalAgents = { postmortem: { sourceNode: 'worker' } };
  const renamed = replaceNode(d, 'worker', { ...node('implement') });
  assert.equal(renamed.runtime.globalAgents?.postmortem?.sourceNode, 'implement');
  assert.equal(d.runtime.globalAgents.postmortem?.sourceNode, 'worker');
  assert.equal(renamed.runtime.nodes.implement.model, 'opaque/model');
  assert.equal(renamed.runtime.nodes.worker, undefined);
  assert.equal(renamed.graph.root.children[1].writeBindings[0].value.node, 'implement');
  assert.equal(renamed.graph.root.children[2].branches[0].when.value.name, 'implement');
  assert.match(renamed.graph.root.children[0].instructions, /worker literally/);
  assert.equal(d.graph.root.children[0].name, 'worker');
});
test('rename collision fails without mutating original document', () => {
  const d = fixture();
  assert.throws(() => replaceNode(d, 'worker', node('review')), /already exists/);
  assert.equal(d.runtime.nodes.worker.model, 'opaque/model');
});
test('connecting in either direction gives a stable semantic sequence', () => {
  const d = fixture();
  assert.deepEqual(
    connectAfter(d, 'root', 'route', 'worker').graph.root.children.map((n: any) => n.name),
    ['review', 'route', 'worker']
  );
  assert.deepEqual(
    connectAfter(d, 'root', 'worker', 'route').graph.root.children.map((n: any) => n.name),
    ['worker', 'route', 'review']
  );
  assert.throws(() => connectAfter(d, 'root', 'worker', 'worker'), /itself/);
});
test('removing a subtree prunes bindings without destroying references awaiting repair', () => {
  const d = fixture();
  const removed = removeNode(d, 'root', 'worker');
  assert.equal(removed.runtime.nodes.worker, undefined);
  assert.equal(removed.graph.root.children[0].writeBindings[0].value.node, 'worker');
  assert.equal(d.graph.root.children.length, 3);
});
test('otherwise branch does not move into guarded branches', () => {
  const d = fixture();
  assert.deepEqual(reorder(d, 'route', 'done', -1), d);
});
test('root deletion fails closed and an empty group remains an editable draft', () => {
  const d = fixture();
  assert.throws(() => removeNode(d, 'root', 'root'), /root/);
  const empty = removeNode(d, 'route', 'failed');
  assert.equal(empty.graph.root.children[2].branches.length, 0);
  assertDocument(empty);
});
test('malformed imports fail before recursive rendering', () => {
  for (const value of [null, [], {}, { graph: { root: null }, runtime: { nodes: {} } }])
    assert.throws(() => assertDocument(value));
  const d = fixture();
  d.graph.root.children.push(node('worker'));
  assert.throws(() => assertDocument(d), /Duplicate/);
  const bad = fixture();
  bad.graph.root = { kind: 'loop', name: 'loop', body: null };
  assert.throws(() => assertDocument(bad));
});
test('advanced graph and runtime fields survive graph operations', () => {
  const d = fixture();
  d.runtime.nodes.worker.connections = { account: ['API_KEY'] };
  d.runtime.nodes.worker.sessionScope = 'node_instance';
  const changed = reorder(d, 'root', 'review', -1);
  assert.deepEqual(changed.runtime, d.runtime);
  assertDocument(changed);
});

test('raw postmortem settings must be safe to render and edit', () => {
  const d = fixture();
  for (const postmortem of [
    'bad',
    { sourceNode: {} },
    { runtime: { kind: 'agent', model: {} } },
    { runtime: { kind: 'agent', lane: { harness: {}, provider: 'openai' } } },
  ]) {
    assert.throws(() =>
      assertDocument({ ...d, runtime: { ...d.runtime, globalAgents: { postmortem } } })
    );
  }
});
test('malformed render-facing fields stay out of the canvas', () => {
  for (const bad of [null, { x: 1 }, ['model']]) {
    const d = fixture();
    d.runtime.nodes.worker.model = bad as any;
    assert.throws(() => assertDocument(d), /must be text/);
  }
  const d = fixture();
  d.graph.root = { kind: 'fail', name: 'bad', reason: { x: 1 } };
  assert.throws(() => assertDocument(d), /must be text/);
  d.graph.root = { kind: ['step'] as any, name: 'bad' };
  assert.throws(() => assertDocument(d), /supported kind/);
  d.graph.root = { kind: '__proto__', name: 'bad' };
  assert.throws(() => assertDocument(d), /supported kind/);
});
test('reserved JavaScript property names remain ordinary node keys', () => {
  for (const name of ['__proto__', 'constructor', 'toString']) {
    const d = replaceNode(fixture(), 'worker', node(name));
    assert.equal(Object.hasOwn(d.runtime.nodes, name), true);
    assert.equal(d.runtime.nodes[name].model, 'opaque/model');
    assert.equal(JSON.parse(JSON.stringify(d)).runtime.nodes[name].model, 'opaque/model');
    assertDocument(d);
  }
});
test('new group children cannot collide with an existing graph node', () => {
  for (const kind of ['seq', 'par', 'loop']) {
    const d = fixture();
    d.graph.root.children.push({
      kind: 'succeed',
      name: kind + '_done',
      output: { kind: 'null' },
      bindings: [],
    });
    const next = addNode(d, 'root', kind).document;
    assertDocument(next);
  }
});

for (const kind of ['loop', 'map']) {
  test(`${kind} body replacement preserves parent metadata and external references`, () => {
    const d = fixture();
    const container = {
      kind,
      name: 'container',
      body: d.graph.root.children[0],
      state: { kind: 'null' },
      maxIterations: 3,
      maxItems: 4,
      over: { source: 'state', path: ['a.b'] },
      until: { kind: 'opaque' },
      promotedStatePaths: [['x']],
    };
    d.graph.root.children[0] = container;
    const replaced = replaceBody(d, 'container', 'seq');
    assertDocument(replaced);
    const c = replaced.graph.root.children[0];
    assert.equal(c.body.kind, 'seq');
    assert.deepEqual(c.over, container.over);
    assert.deepEqual(c.until, container.until);
    assert.deepEqual(c.promotedStatePaths, container.promotedStatePaths);
    assert.equal(replaced.runtime.nodes.worker, undefined);
    assert.deepEqual(replaced.runtime.nodes.review, d.runtime.nodes.review);
    assert.equal(replaced.graph.root.children[1].writeBindings[0].value.node, 'worker');
    assert.equal(d.graph.root.children[0].body.name, 'worker');
    const agent = replaceBody(replaced, 'container', 'step');
    const name = agent.graph.root.children[0].body.name;
    // The new agent starts on the model the profile's remaining agent already uses.
    assert.deepEqual(agent.runtime.nodes[name], {
      kind: 'agent',
      model: replaced.runtime.nodes.review.model,
    });
  });
}
test('wrapping preserves runtime identity, literal path segments, and exposed writes', () => {
  const d = fixture(),
    worker = d.graph.root.children[0];
  worker.writeBindings = [{ target: ['a.b'] }, { target: ['a', 'b'] }, { target: ['a.b'] }];
  d.graph.root.children[0] = {
    kind: 'loop',
    name: 'loop',
    body: worker,
    state: { kind: 'null' },
    promotedStatePaths: [],
  };
  const wrapped = wrapBody(d, 'loop');
  const seq = wrapped.document.graph.root.children[0].body;
  assert.equal(seq.name, wrapped.name);
  assert.deepEqual(seq.children[0], worker);
  assert.deepEqual(seq.promotedStatePaths, [['a.b'], ['a', 'b']]);
  assert.deepEqual(wrapped.document.runtime, d.runtime);
});
test('generated identities cannot rebind dangling guards or output references', () => {
  const d = fixture();
  d.graph.root.children[0] = {
    kind: 'loop',
    name: 'loop',
    state: { kind: 'null' },
    body: { ...node('verifier'), kind: 'verifier' },
    until: {
      kind: 'in',
      value: { source: 'signal', name: 'verifier', field: 'verdict' },
      labels: ['accepted'],
    },
    promotedStatePaths: [],
    maxIterations: 3,
  };
  const first = replaceBody(d, 'loop', 'verifier');
  const second = replaceBody(first, 'loop', 'verifier');
  assert.equal(first.graph.root.children[0].body.name, 'verifier_2');
  assert.equal(second.graph.root.children[0].body.name, 'verifier_3');
  assert.equal(second.graph.root.children[0].until.value.name, 'verifier');
  assert.equal(uniqueName(second.graph.root, 'worker'), 'worker_2');
  assert.equal(uniqueName(second.graph.root, 'mentioned_in_prose'), 'mentioned_in_prose');
});

test('portable profile JSON rejects environment references and definitions', () => {
  const doc = fixture();
  assertDocument(doc);
  for (const environment of [
    { id: 'environment-1' },
    { setup: 'apt-get install make' },
    { startup: 'npm ci' },
    { id: 'environment-1', startup: 'hidden override' },
    {},
    [],
    null,
    { id: '' },
    { id: ' ' },
    { id: 'x'.repeat(257) },
  ]) {
    assert.throws(
      () =>
        assertDocument(
          JSON.parse(
            JSON.stringify({
              ...doc,
              runtime: { ...doc.runtime, environment },
            })
          )
        ),
      /Environments belong to run submission/
    );
  }
});

test('runtime size may be omitted or target-owned without changing imported values', () => {
  const doc = fixture();
  delete doc.runtime.size;
  assertDocument(doc);
  assert.equal(Object.hasOwn(doc.runtime, 'size'), false);
  doc.runtime.size = null;
  const imported = JSON.parse(JSON.stringify(doc)) as Document;
  assertDocument(imported);
  assert.equal(Object.hasOwn(imported.runtime, 'size'), true);
  assert.equal(imported.runtime.size, null);
  doc.runtime.size = 'future-box/v2';
  assertDocument(doc);
  assert.equal(doc.runtime.size, 'future-box/v2');
  assert.throws(
    () => assertDocument({ ...doc, runtime: { ...doc.runtime, size: 4 } }),
    /Runtime size must be text/
  );
});

test('native configuration is lossless through document JSON and lane changes', () => {
  const doc = fixture();
  doc.runtime.nodes.worker = {
    kind: 'agent',
    model: 'opaque',
    harnessConfig: {
      args: ['--tools', 'Read,Grep,Glob'],
      options: { futureNativeKey: { nested: [null, true] } },
    },
  };
  assertDocument(doc);
  const roundTrip = JSON.parse(JSON.stringify(doc)) as Document;
  roundTrip.runtime.nodes.worker.lane = { harness: 'copilot', provider: 'github' };
  assertDocument(roundTrip);
  assert.deepEqual(
    roundTrip.runtime.nodes.worker.harnessConfig,
    doc.runtime.nodes.worker.harnessConfig
  );
});

test('a new agent takes the model only when every other agent agrees on it', () => {
  const runtime = (nodes: Record<string, any>) => ({ harness: 'h', provider: 'p', nodes });
  assert.deepEqual(newAgentBinding(runtime({})), { kind: 'agent', model: '' });
  assert.deepEqual(
    newAgentBinding(
      runtime({
        a: { kind: 'agent', model: 'opaque-1', effort: 'low' },
        b: { kind: 'agent', model: 'opaque-1', effort: 'low' },
        delivery: { kind: 'git_delivery' },
      })
    ),
    { kind: 'agent', model: 'opaque-1', effort: 'low' }
  );
  // Agents that share a model but not an effort hand on the model alone.
  assert.deepEqual(
    newAgentBinding(
      runtime({
        a: { kind: 'agent', model: 'opaque-1', effort: 'low' },
        b: { kind: 'agent', model: 'opaque-1' },
      })
    ),
    { kind: 'agent', model: 'opaque-1' }
  );
  // Two models in use, or a model on a lane of its own, give no answer.
  assert.deepEqual(
    newAgentBinding(
      runtime({ a: { kind: 'agent', model: 'opaque-1' }, b: { kind: 'agent', model: 'opaque-2' } })
    ),
    { kind: 'agent', model: '' }
  );
  assert.deepEqual(
    newAgentBinding(
      runtime({ a: { kind: 'agent', model: 'x', lane: { harness: 'other', provider: 'q' } } })
    ),
    { kind: 'agent', model: '' }
  );
});

test('removing a step also removes the failure route that only caught its errors', () => {
  const errorOf = (name: string) => ({
    kind: 'in',
    value: { name, source: 'error', field: null },
    labels: ['crash', 'malformed', 'refusal', 'timeout'],
  });
  const step = (name: string) => ({ kind: 'step', name, worker: `agent.${name}@1` });
  const fail = (name: string) => ({ kind: 'fail', name, reason: 'activity_failed' });
  const document = {
    name: 'p',
    graph: {
      initialInput: { kind: 'record', fields: {} },
      root: {
        kind: 'seq',
        name: 'run',
        children: [
          step('first'),
          {
            kind: 'choice',
            name: 'on_error',
            branches: [{ when: errorOf('first'), node: fail('first_failed') }],
            otherwise: {
              kind: 'seq',
              name: 'continuation',
              children: [
                step('second'),
                {
                  kind: 'choice',
                  name: 'on_error_2',
                  branches: [
                    // Inside a "for each item" group the same route counts failed items.
                    {
                      when: { ...errorOf('second'), kind: 'k_of_map', count: 1 },
                      node: fail('second_failed'),
                    },
                    // A route that also asks about something else stays as authored.
                    {
                      when: {
                        kind: 'in',
                        value: { name: 'first', source: 'signal', field: 'x' },
                        labels: ['a'],
                      },
                      node: fail('other'),
                    },
                  ],
                  otherwise: { kind: 'succeed', name: 'done' },
                },
              ],
            },
          },
        ],
      },
    },
    runtime: {
      harness: 'h',
      provider: 'p',
      nodes: { first: { kind: 'agent', model: 'm' }, second: { kind: 'agent', model: 'm' } },
    },
  } as unknown as Document;
  const before = structuredClone(document);
  const next = removeNode(document, 'run', 'first');
  assert.deepEqual(document, before, 'the source document is not changed');
  // The decision that only caught the removed step's error gives way to what it continued with.
  assert.deepEqual(
    next.graph.root.children.map((child: any) => child.name),
    ['continuation']
  );
  assert.equal(next.runtime.nodes.first, undefined);
  const continuation = next.graph.root.children[0];
  assert.deepEqual(
    continuation.children.map((child: any) => child.name),
    ['second', 'on_error_2']
  );
  assert.equal(continuation.children[1].branches.length, 2, 'other routes are untouched');
  // Removing the second step drops only its own error route.
  const last = removeNode(next, 'continuation', 'second');
  const decision = last.graph.root.children[0].children[0];
  assert.deepEqual(
    decision.branches.map((branch: any) => branch.node.name),
    ['other']
  );
});
