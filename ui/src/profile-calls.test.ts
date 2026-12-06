import test from 'node:test';
import assert from 'node:assert/strict';
import { allNodes, type Document, type GraphNode } from './domain';
import {
  callFields,
  calledProfiles,
  openCalls,
  supplyCallInputs,
  type SavedProfiles,
} from './profile-calls';
import { projectWorkflow } from './workflow-projection';

const text = { type: { kind: 'string' }, required: true };
const record = (fields: Record<string, unknown> = {}) => ({ kind: 'record', fields });
const step = (name: string, kind = 'step'): GraphNode => ({
  kind,
  name,
  worker: 'worker@1',
  input: { kind: 'null' },
  output: record({ result: text }),
  inputBindings: [],
  writeBindings: [{ target: ['kept'], value: { node: name, channel: 'out', path: ['result'] } }],
});
const seq = (name: string, state: unknown, children: GraphNode[]): GraphNode => ({
  kind: 'seq',
  name,
  state,
  children,
});
const done = (name: string, fields: Record<string, unknown>): GraphNode => ({
  kind: 'succeed',
  name,
  output: record(fields),
  bindings: [],
});
const call = (name: string, profile: string): GraphNode => ({ kind: 'profile', name, profile });
const document = (name: string, input: unknown, root: GraphNode, nodes = {}): Document => ({
  name,
  graph: { profile: 'full', root, initialInput: input, policy: {} },
  runtime: { harness: 'claude', provider: 'anthropic', nodes },
});

// A saved review: a reviewer decides, the profile returns a summary on either outcome.
const review = document(
  'review',
  record({ task: text, branch: text }),
  seq('run', record({ task: text, branch: text }), [
    step('reviewer', 'verifier'),
    {
      kind: 'choice',
      name: 'verdict',
      branches: [
        {
          when: {
            kind: 'in',
            value: { source: 'signal', name: 'reviewer', signal: 'verdict' },
            set: ['accepted'],
          },
          node: done('accepted', { summary: text }),
        },
      ],
      otherwise: done('rejected', { summary: text, reason: text }),
    },
  ]),
  { reviewer: { kind: 'agent', model: 'model-a' } }
);
// A saved profile that runs the review in turn, and one that runs itself.
const audit = document(
  'audit',
  record({ task: text }),
  seq('run', record({ task: text }), [call('check', 'review'), done('done', {})])
);
const mirror = document(
  'mirror',
  record(),
  seq('run', record(), [call('again', 'mirror'), done('done', {})])
);
const saved: SavedProfiles = { review, audit, mirror, gone: null };

// The edited workflow: the review runs inside a loop that knows only the task.
const workflow = () =>
  document(
    'ship',
    record({ task: text }),
    seq('run', record({ task: text }), [
      step('build'),
      {
        kind: 'loop',
        name: 'rounds',
        state: record({ task: text }),
        maxIterations: 2,
        body: seq('rounds_body', record({ task: text }), [call('profile', 'review')]),
      },
      done('complete', {}),
    ]),
    { build: { kind: 'agent', model: 'model-b' } }
  );

test('a call takes the inputs of its saved profile and returns what the profile always completes with', () => {
  const draft = workflow();
  const node = allNodes(draft.graph.root).find((entry) => entry.name === 'profile')!;
  assert.deepEqual(calledProfiles(draft.graph.root), ['review']);
  assert.deepEqual(callFields(draft, node, review), {
    inputs: [
      { name: 'task', type: { kind: 'string' }, required: true, supplied: true },
      { name: 'branch', type: { kind: 'string' }, required: true, supplied: false },
    ],
    // Only what every way of completing returns: a later step cannot count on "reason".
    outputs: [{ name: 'summary', type: { kind: 'string' }, required: true }],
  });
  // Nothing to show while the saved profile is unread, or when it cannot be read.
  assert.equal(callFields(draft, node, undefined), undefined);
  assert.equal(callFields(draft, node, null), undefined);
  // A result whose type differs between completions is not one later steps can read either.
  const clash = document(
    'clash',
    record(),
    seq('run', record(), [
      step('reviewer', 'verifier'),
      {
        kind: 'choice',
        name: 'verdict',
        branches: [{ when: {}, node: done('scored', { score: { type: { kind: 'integer' } } }) }],
        otherwise: done('graded', { score: text, grade: text }),
      },
    ])
  );
  assert.deepEqual(callFields(draft, node, clash)?.outputs, []);
  const widened = structuredClone(clash);
  (widened.graph.root as any).children[1].otherwise.output.fields.score = {
    type: { kind: 'number' },
    required: true,
  };
  assert.deepEqual(
    callFields(draft, node, widened)?.outputs.map((field) => field.name),
    ['score']
  );
  // Every completion counts, not only against the first: two later ones that disagree on a field
  // of a record leave the record without a common type.
  const nested = (fields: Record<string, unknown>) => ({
    type: record(fields),
    required: true,
  });
  const three = document(
    'three',
    record(),
    seq('run', record(), [
      step('reviewer', 'verifier'),
      {
        kind: 'choice',
        name: 'verdict',
        branches: [
          { when: {}, node: done('empty', { result: nested({}) }) },
          {
            when: {},
            node: done('counted', { result: nested({ x: { type: { kind: 'integer' } } }) }),
          },
        ],
        otherwise: done('named', { result: nested({ x: text }) }),
      },
    ])
  );
  assert.deepEqual(callFields(draft, node, three)?.outputs, []);
  (three.graph.root as any).children[1].otherwise.output.fields.result = nested({
    x: { type: { kind: 'number' } },
  });
  assert.deepEqual(
    callFields(draft, node, three)?.outputs.map((field) => field.name),
    ['result']
  );
  // A profile that runs another returns its own result, not the other's.
  const outer = document('top', record({ task: text }), call('outer', 'audit'));
  assert.deepEqual(callFields(outer, outer.graph.root, audit)?.outputs, []);
});

test('missing inputs are declared as run inputs and in every group around the call', () => {
  const draft = workflow();
  const next = supplyCallInputs(draft, 'profile', review);
  const states = allNodes(next.graph.root)
    .filter((node) => node.state)
    .map((node) => [node.name, Object.keys(node.state.fields)]);
  assert.deepEqual(Object.keys(next.graph.initialInput.fields), ['task', 'branch']);
  assert.deepEqual(states, [
    ['run', ['task', 'branch']],
    ['rounds', ['task', 'branch']],
    ['rounds_body', ['task', 'branch']],
  ]);
  const node = allNodes(next.graph.root).find((entry) => entry.name === 'profile')!;
  assert.ok(callFields(next, node, review)!.inputs.every((field) => field.supplied));
  // The draft is not changed in place, and a declared name keeps its own type.
  assert.deepEqual(Object.keys(draft.graph.initialInput.fields), ['task']);
  const typed = workflow();
  typed.graph.initialInput.fields.branch = { type: { kind: 'integer' }, required: true };
  assert.deepEqual(supplyCallInputs(typed, 'profile', review).graph.initialInput.fields.branch, {
    type: { kind: 'integer' },
    required: true,
  });
  // A group without state gets one that can hold the inputs.
  const bare = document(
    'bare',
    { kind: 'null' },
    seq('run', { kind: 'null' }, [call('c', 'review')])
  );
  const filled = supplyCallInputs(bare, 'c', review);
  assert.deepEqual(Object.keys(filled.graph.initialInput.fields), ['task', 'branch']);
  assert.deepEqual(Object.keys(filled.graph.root.state.fields), ['task', 'branch']);
});

test('an opened call holds a copy of its saved steps, named as a run names them', () => {
  const draft = workflow();
  const before = JSON.stringify(draft);
  assert.equal(openCalls(draft, saved, new Set()).document, draft);
  assert.equal(openCalls(draft, saved, new Set(['build'])).document, draft);

  const { document: view, inside } = openCalls(draft, saved, new Set(['profile']));
  assert.equal(JSON.stringify(draft), before);
  const node = allNodes(view.graph.root).find((entry) => entry.name === 'profile')!;
  assert.deepEqual(
    allNodes(node.body).map((entry) => entry.name),
    ['profile.run', 'profile.reviewer', 'profile.verdict', 'profile.accepted', 'profile.rejected']
  );
  assert.deepEqual(node.initialInput, review.graph.initialInput);
  // What the steps refer to is renamed with them, and their runtime settings come along.
  const [reviewer, verdict] = node.body.children;
  assert.equal(reviewer.writeBindings[0].value.node, 'profile.reviewer');
  assert.equal(verdict.branches[0].when.value.name, 'profile.reviewer');
  assert.deepEqual(view.runtime.nodes['profile.reviewer'], {
    kind: 'agent',
    model: 'model-a',
    lane: { harness: 'claude', provider: 'anthropic' },
  });
  assert.deepEqual(inside.get('profile.reviewer'), {
    profile: 'review',
    document: review,
    name: 'reviewer',
  });
  assert.equal(inside.has('profile'), false);
  assert.equal(inside.has('build'), false);

  // The canvas draws the call as a group and titles its steps by their own names.
  const drawn = projectWorkflow(view);
  assert.ok(
    drawn.regions.some((region) => region.owner === 'profile' && region.kind === 'profile')
  );
  assert.equal(drawn.nodes.find((entry) => entry.owner === 'profile.reviewer')?.label, 'Reviewer');
  assert.equal(drawn.nodes.find((entry) => entry.owner === 'build')?.label, 'Build');
  // The profile completing ends the profile, not the loop it runs in: the loop still runs 2 rounds.
  assert.equal(
    drawn.regions.find((region) => region.owner === 'rounds')?.label,
    'Rounds · 2 rounds'
  );
});

test('a call inside an opened call opens too; one that runs itself, or cannot be read, stays shut', () => {
  const draft = document(
    'top',
    record({ task: text }),
    seq('run', record({ task: text }), [
      call('outer', 'audit'),
      call('self', 'mirror'),
      call('lost', 'gone'),
    ])
  );
  const { document: view, inside } = openCalls(
    draft,
    saved,
    new Set(['outer', 'outer.check', 'self', 'self.again', 'lost'])
  );
  assert.deepEqual(inside.get('outer.check.reviewer'), {
    profile: 'review',
    document: review,
    name: 'reviewer',
  });
  assert.equal(inside.get('outer.check')?.profile, 'audit');
  const names = allNodes(view.graph.root).map((node) => node.name);
  assert.ok(names.includes('outer.check.verdict'));
  assert.ok(names.includes('self.again'));
  assert.ok(!names.some((name) => name.startsWith('self.again.')));
  assert.ok(!names.some((name) => name.startsWith('lost.')));
  // A step inside the inner call is titled by its own name as well.
  const drawn = projectWorkflow(view);
  assert.equal(
    drawn.nodes.find((entry) => entry.owner === 'outer.check.reviewer')?.label,
    'Reviewer'
  );
  assert.equal(drawn.nodes.find((entry) => entry.owner === 'outer.check')?.label, 'Check');
});

test('an opened call is drawn as its saved profile is drawn on its own', () => {
  // The editor writes a failure check after a step and folds it away; it stays folded here.
  const guarded = document(
    'guarded',
    record(),
    seq('run', record(), [
      step('worker'),
      {
        kind: 'choice',
        name: 'on_error',
        branches: [
          {
            when: {
              kind: 'in',
              value: { source: 'error', name: 'worker', field: null },
              labels: ['crash', 'malformed', 'refusal', 'timeout'],
            },
            node: { kind: 'fail', name: 'worker_failed', reason: 'execution_failed' },
          },
        ],
        otherwise: seq('continuation', record(), [done('done', {})]),
      },
    ])
  );
  const draft = document('top', record(), seq('run', record(), [call('c', 'guarded')]));
  const labels = (drawn: ReturnType<typeof projectWorkflow>) =>
    drawn.nodes.map((entry) => `${entry.role}:${entry.label}`);
  assert.deepEqual(labels(projectWorkflow(guarded)), ['activity:Worker', 'completion:Complete']);
  assert.deepEqual(
    labels(projectWorkflow(openCalls(draft, { guarded }, new Set(['c'])).document)),
    ['activity:C', 'activity:Worker', 'completion:Complete profile']
  );
});
