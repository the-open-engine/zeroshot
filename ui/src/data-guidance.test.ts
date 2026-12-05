import test from 'node:test';
import assert from 'node:assert/strict';
import { collectionHints, inputHints, unavailableSource } from './data-guidance';
import type { Document, GraphNode } from './domain';
import type { NodeDataSource } from './node-data';

const text = { kind: 'string' };
const field = (type: unknown) => ({ type, required: true });
const record = (fields: Record<string, unknown>) => ({ kind: 'record', fields });

/** A run over `tickets`, each handled by one step inside a "For each item" group. */
function profile(
  items: unknown,
  bindings: unknown[],
  over: unknown = { source: 'state', path: ['tickets'] }
) {
  const state = record({ tickets: field({ kind: 'array', items }), tone: field(text) });
  const drafter: GraphNode = {
    kind: 'step',
    name: 'drafter',
    worker: 'agent.drafter@1',
    instructions: 'Reply to the ticket.',
    input: record(
      Object.fromEntries((bindings as any[]).map((binding) => [binding.target[0], field(text)]))
    ),
    output: record({ reply: field(text) }),
    inputBindings: bindings,
    writeBindings: [],
  } as GraphNode;
  const map = {
    kind: 'map',
    name: 'each_ticket',
    state,
    ...(over ? { over } : {}),
    maxItems: 4,
    body: { kind: 'seq', name: 'each_ticket_body', state, children: [drafter] },
  } as unknown as GraphNode;
  const document = {
    name: 'tickets',
    graph: {
      initialInput: state,
      root: { kind: 'seq', name: 'run', state, children: [map] },
    },
    runtime: { harness: 'h', provider: 'p', nodes: { drafter: { kind: 'agent', model: 'm' } } },
  } as unknown as Document;
  return { document, map, drafter };
}

test('a list of plain values cannot hand its item to a step, and the hint says where to fix it', () => {
  const { document, map, drafter } = profile(text, [
    { target: ['ticket'], value: { source: 'state', path: ['tickets'] } },
  ]);
  const hints = inputHints(document, drafter);
  assert.equal(hints.length, 2);
  assert.equal(hints[0].tone, 'warning');
  assert.match(hints[0].text, /Each item of this list is a text value/);
  assert.deepEqual(hints[0].go, { node: 'run', label: 'Open run inputs' });
  // The input that looks like "the ticket" is the whole list: said on that input.
  assert.deepEqual(
    { field: hints[1].field, tone: hints[1].tone },
    { field: 'ticket', tone: 'warning' }
  );
  assert.match(hints[1].text, /whole list/);
  assert.match(collectionHints(document, map)[0].text, /Each item of this list is a text value/);
});

test('items with named fields are readable; a step that reads none of them is told so', () => {
  const items = record({ file: field(text) });
  const unread = profile(items, [{ target: ['tone'], value: { source: 'state', path: ['tone'] } }]);
  assert.deepEqual(
    inputHints(unread.document, unread.drafter).map((hint) => hint.tone),
    ['note']
  );
  assert.match(inputHints(unread.document, unread.drafter)[0].text, /reads nothing from the item/);
  const read = profile(items, [{ target: ['file'], value: { source: 'item', path: ['file'] } }]);
  assert.deepEqual(inputHints(read.document, read.drafter), []);
  assert.deepEqual(collectionHints(read.document, read.map), []);
});

test('a group without a list sends the author to choose one first', () => {
  const { document, map, drafter } = profile(text, [], null);
  assert.match(collectionHints(document, map)[0].text, /Choose the list to work through/);
  const [hint] = inputHints(document, drafter);
  assert.deepEqual(hint.go, { node: 'each_ticket', label: 'Open each ticket' });
});

test('a step outside any group that receives nothing is pointed at its inputs', () => {
  const state = record({ task: field(text) });
  const worker = {
    kind: 'step',
    name: 'worker',
    worker: 'agent.worker@1',
    instructions: 'Do it.',
    input: record({}),
    output: record({}),
    inputBindings: [],
    writeBindings: [],
  } as unknown as GraphNode;
  const document = {
    name: 'one',
    graph: { initialInput: state, root: { kind: 'seq', name: 'run', state, children: [worker] } },
    runtime: { harness: 'h', provider: 'p', nodes: { worker: { kind: 'agent', model: 'm' } } },
  } as unknown as Document;
  assert.match(inputHints(document, worker)[0].text, /receives nothing yet/);
  worker.input = record({ task: field(text) });
  worker.inputBindings = [{ target: ['task'], value: { source: 'state', path: ['task'] } }];
  assert.deepEqual(inputHints(document, worker), []);
});

test('with no run inputs and no earlier step, the hint leads to where a run is given something', () => {
  const state = { kind: 'record', fields: {} };
  const worker = {
    kind: 'step',
    name: 'worker',
    worker: 'agent.worker@1',
    instructions: 'Do it.',
    input: { kind: 'record', fields: {} },
    output: { kind: 'record', fields: {} },
    inputBindings: [],
    writeBindings: [],
  } as unknown as GraphNode;
  const document = {
    name: 'empty',
    graph: { initialInput: state, root: { kind: 'seq', name: 'run', state, children: [worker] } },
    runtime: { harness: 'h', provider: 'p', nodes: { worker: { kind: 'agent', model: 'm' } } },
  } as unknown as Document;
  const [hint] = inputHints(document, worker);
  assert.match(hint.text, /nothing to receive yet/);
  assert.deepEqual(hint.go, { node: 'run', label: 'Open run inputs' });
});

test('inside a group an earlier step is readable once a decision ends the run on its failure', () => {
  const { document, map, drafter } = profile(record({ subject: field(text) }), []);
  const sender = { ...drafter, name: 'sender', worker: 'agent.sender@1' } as GraphNode;
  const body = map.body as GraphNode;
  const reply: NodeDataSource = {
    kind: 'node_output',
    node: 'drafter',
    channel: 'out',
    path: ['reply'],
  };
  const failed = (name: string) => ({
    kind: 'in',
    value: { name, source: 'error', field: null },
    labels: ['crash', 'malformed', 'refusal', 'timeout'],
  });
  const check = (when: unknown, ...before: GraphNode[]) => {
    body.children = [
      drafter,
      {
        kind: 'choice',
        name: 'drafted',
        branches: [
          ...before.map((node) => ({ when, node })),
          { when, node: { kind: 'fail', name: 'stop' } },
        ],
        otherwise: { kind: 'seq', name: 'then', children: [sender] },
      } as unknown as GraphNode,
    ];
    return unavailableSource(document, sender, reply);
  };
  // Side by side, the editor has no place to say what a failed draft means for the sender.
  body.children = [drafter, sender];
  assert.equal(unavailableSource(document, sender, reply), 'map');
  assert.equal(
    unavailableSource(document, sender, { kind: 'run_input', path: ['tone'] }),
    undefined
  );
  // The author said it: a failed draft ends the run before the sender starts.
  assert.equal(check(failed('drafter')), undefined);
  // A decision about another step, or one that fails the run second, does not say it.
  assert.equal(check(failed('someone_else')), 'map');
  // Nor does one about a neighbour of the draft in the same stage: the draft can still fail.
  const aside = { ...drafter, name: 'aside', worker: 'agent.aside@1' } as GraphNode;
  const staged = (when: unknown) => {
    check(when);
    body.children = [
      { kind: 'seq', name: 'stage', children: [drafter, aside] } as GraphNode,
      (body.children as GraphNode[])[1],
    ];
    return unavailableSource(document, sender, reply);
  };
  assert.equal(staged(failed('aside')), 'map');
  assert.equal(staged({ kind: 'any', guards: [failed('aside'), failed('drafter')] }), undefined);
  // A decision's result exists once the step on the path it took has not failed: a check on
  // every path's step handles it, as the one the editor writes after a decision does.
  const routed = (when: unknown) => {
    check(when);
    body.children = [
      {
        kind: 'choice',
        name: 'route',
        branches: [{ when: failed('nobody'), node: drafter }],
        otherwise: aside,
      } as unknown as GraphNode,
      (body.children as GraphNode[])[1],
    ];
    return unavailableSource(document, sender, { ...reply, node: 'route' });
  };
  assert.equal(routed({ kind: 'any', guards: [failed('aside'), failed('drafter')] }), undefined);
  assert.equal(routed(failed('drafter')), 'map');
  assert.equal(check(failed('drafter'), { kind: 'seq', name: 'first', children: [] }), 'map');
});

test('inside a group a saved profile’s result is readable: nothing an agent does can fail before it', () => {
  const { document, map, drafter } = profile(record({ subject: field(text) }), []);
  const body = map.body as GraphNode;
  const call = { kind: 'profile', name: 'lookup', profile: 'ticket-lookup' } as GraphNode;
  const customer: NodeDataSource = {
    kind: 'node_output',
    node: 'lookup',
    channel: 'out',
    path: ['customer'],
  };
  const resolved = {
    ...document,
    profileOutputs: { lookup: [{ path: ['customer'], type: text }] },
  };
  body.children = [call, drafter];
  assert.equal(unavailableSource(resolved, drafter, customer), undefined);
  // Its steps, once shown in place, are the saved profile's own: they do not change that.
  call.body = { kind: 'seq', name: 'lookup_steps', children: [{ ...drafter, name: 'inner' }] };
  assert.equal(unavailableSource(resolved, drafter, customer), undefined);
  assert.deepEqual(
    inputHints(resolved, drafter).filter((hint) => /cannot be connected yet/.test(hint.text)),
    []
  );
  // Beside a path that can end the run in a parallel group, or on one path of a decision, the
  // value may not be there: the server does not take it as handled either.
  const ends = {
    kind: 'choice',
    name: 'gate',
    branches: [{ when: {}, node: { kind: 'fail', name: 'stop' } }],
    otherwise: { kind: 'profile', name: 'noop', profile: 'noop' },
  } as unknown as GraphNode;
  const checks = { kind: 'par', name: 'checks', branches: [ends, call] } as unknown as GraphNode;
  body.children = [checks, drafter];
  assert.equal(unavailableSource(resolved, drafter, customer), 'map');
  const route = { kind: 'choice', name: 'route', branches: [{ when: {}, node: call }] };
  body.children = [route as unknown as GraphNode, drafter];
  assert.equal(unavailableSource(resolved, drafter, customer), 'map');
  // In one stage with an agent step, that step can fail before the reader starts: the server
  // asks for the stage's failure to be handled, which the editor cannot do inside the group.
  const aside = { ...drafter, name: 'aside', worker: 'agent.aside@1' } as GraphNode;
  body.children = [{ kind: 'seq', name: 'stage', children: [call, aside] } as GraphNode, drafter];
  assert.equal(unavailableSource(resolved, drafter, customer), 'map');
});

test('a saved profile’s results are something to receive, also where a run is given nothing', () => {
  const state = { kind: 'record', fields: {} };
  const worker = {
    kind: 'step',
    name: 'worker',
    worker: 'agent.worker@1',
    instructions: 'Do it.',
    input: state,
    output: state,
    inputBindings: [],
    writeBindings: [],
  } as unknown as GraphNode;
  const call = { kind: 'profile', name: 'lookup', profile: 'ticket-lookup' } as GraphNode;
  const document = {
    name: 'empty',
    graph: {
      initialInput: state,
      root: { kind: 'seq', name: 'run', state, children: [call, worker] },
    },
    runtime: { harness: 'h', provider: 'p', nodes: { worker: { kind: 'agent', model: 'm' } } },
    profileOutputs: { lookup: [{ path: ['customer'], type: text }] },
  } as unknown as Document;
  const [hint] = inputHints(document, worker);
  assert.match(hint.text, /receives nothing yet\. Add an input/);
  assert.equal(hint.go, undefined);
});
