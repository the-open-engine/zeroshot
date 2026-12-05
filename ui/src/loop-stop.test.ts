import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement, isValidElement, type ReactElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { createServer } from 'vite';
import { fileURLToPath } from 'node:url';
import type { Document, GraphNode } from './domain';
import { freshGuard, newGuardKind } from './guards';
import { chosenStop, limitFails, loopStopCandidates, stopChoices, withStop } from './loop-stop';
import { LoopStopField } from './LoopStopField';

const verifier = (name: string): GraphNode => ({
  kind: 'verifier',
  name,
  signals: { verdict: ['accepted', 'rejected'] },
});
const worker = { kind: 'step', name: 'compose_report' };
const conditional = verifier('feasibility_review');
const loop: GraphNode = {
  kind: 'loop',
  name: 'rounds',
  maxIterations: 3,
  body: {
    kind: 'seq',
    name: 'round_body',
    children: [
      worker,
      {
        kind: 'choice',
        name: 'planning_execution',
        branches: [
          {
            when: {
              kind: 'in',
              value: { name: worker.name, source: 'error', field: null },
              labels: ['crash'],
            },
            node: { kind: 'fail', name: 'failed', reason: 'failed' },
          },
        ],
        otherwise: conditional,
      },
    ],
  },
};
const document = {
  graph: { root: { kind: 'seq', name: 'run', children: [verifier('earlier_review'), loop] } },
} as unknown as Document;

test('loop candidates exclude Agents/groups/outside results without excluding valid completing-iteration choices', () => {
  const before = structuredClone(document);
  assert.deepEqual(
    loopStopCandidates(loop).map((node) => node.name),
    ['feasibility_review']
  );
  const candidates = loopStopCandidates(loop);
  assert.equal(freshGuard(document, loop, candidates).value.name, conditional.name);
  assert.equal(
    newGuardKind('any', document, loop, candidates).guards[0].value.name,
    conditional.name
  );
  assert.equal(
    freshGuard(document, loop).value.name,
    'earlier_review',
    'generic decision defaults are unchanged'
  );
  assert.deepEqual(document, before);
});

test('availability for conditional, map and partial-join Verifiers stays with native admission', () => {
  const body: GraphNode = {
    kind: 'seq',
    name: 'body',
    children: [
      { kind: 'map', name: 'map', body: verifier('mapped') },
      { kind: 'par', name: 'first', join: { kind: 'any' }, branches: [verifier('partial')] },
      { kind: 'loop', name: 'nested', body: verifier('nested_review') },
    ],
  };
  assert.deepEqual(
    loopStopCandidates({ ...loop, body }).map((node) => node.name),
    ['mapped', 'partial', 'nested_review']
  );
  assert.deepEqual(loopStopCandidates({ kind: 'choice', name: 'choice' }), []);
});

test('UntilEditor preserves invalid authored references for repair, seeds eligible results and leaves decisions unrestricted', async () => {
  const server = await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)),
    configFile: false,
    server: { middlewareMode: true, watch: null, hmr: false, ws: false },
    appType: 'custom',
    optimizeDeps: { noDiscovery: true },
  });
  try {
    const { UntilEditor, GuardEditor } = await server.ssrLoadModule('/src/GuardEditor.tsx');
    const invalid = {
      kind: 'in',
      value: { name: worker.name, source: 'error', field: null },
      labels: ['crash'],
    };
    const before = structuredClone(invalid);
    const html = renderToStaticMarkup(
      createElement(UntilEditor, {
        document,
        node: loop,
        value: invalid,
        onChange: () => assert.fail('rendering must preserve authored references'),
      })
    );
    assert.match(html, /compose_report · error/);
    assert.match(html, /feasibility_review · verdict/);
    assert.doesNotMatch(html, /Loop exits require/);
    assert.doesNotMatch(html, /earlier_review · verdict/);
    assert.deepEqual(invalid, before);
    const valid = {
      ...invalid,
      value: { name: conditional.name, source: 'signal', field: 'verdict' },
      labels: ['accepted'],
    };
    const preserved = renderToStaticMarkup(
      createElement(UntilEditor, { document, node: loop, value: valid, onChange: () => {} })
    );
    assert.doesNotMatch(preserved, /feasibility_review \(unavailable\)/);
    const generic = renderToStaticMarkup(
      createElement(GuardEditor, { document, node: loop, value: invalid, onChange: () => {} })
    );
    assert.match(generic, /selected="">compose_report · error</);
    assert.match(generic, /earlier_review · verdict/);

    let next: any;
    const view = UntilEditor({
      document,
      node: loop,
      onChange: (value: any) => {
        next = value;
      },
    });
    let toggle: ReactElement<any> | undefined;
    function find(value: ReactNode) {
      if (Array.isArray(value)) return value.forEach(find);
      if (!isValidElement(value)) return;
      const element = value as ReactElement<any>;
      if (element.type === 'input' && element.props.type === 'checkbox') toggle = element;
      find(element.props.children);
    }
    find(view);
    assert.ok(toggle && !toggle.props.disabled);
    toggle.props.onChange({ target: { checked: true } });
    assert.equal(next.value.name, conditional.name);
  } finally {
    await server.close();
  }
});

test('a loop stops on any outcome a step inside returns, and keeps its watch for failures', () => {
  const failed = (name: string) => ({
    kind: 'in',
    value: { name, source: 'error', field: null },
    labels: ['crash', 'malformed', 'refusal', 'timeout'],
  });
  const body = {
    kind: 'seq',
    name: 'round',
    children: [
      { kind: 'step', name: 'gather' },
      { kind: 'verifier', name: 'judge', signals: { status: ['sure', 'need_more'] } },
    ],
  };
  const plain: GraphNode = { kind: 'loop', name: 'dig', maxIterations: 3, body, until: null };
  const sure = { node: 'judge', field: 'status', label: 'sure' };
  assert.deepEqual(stopChoices(plain), [
    sure,
    { node: 'judge', field: 'status', label: 'need_more' },
  ]);
  assert.equal(chosenStop(plain), undefined);
  const stopsOnSure = {
    kind: 'in',
    value: { name: 'judge', source: 'signal', field: 'status' },
    labels: ['sure'],
  };
  assert.deepEqual(withStop(plain, sure), stopsOnSure);
  assert.deepEqual(chosenStop({ ...plain, until: stopsOnSure }), sure);
  assert.equal(withStop({ ...plain, until: stopsOnSure }), null);

  // The editor's own watch for failing steps is not the author's choice, and outlives it.
  const watch = { kind: 'any', guards: [failed('gather'), failed('judge')] };
  const watched = { ...plain, until: watch };
  assert.equal(chosenStop(watched), undefined);
  const both = withStop(watched, sure);
  assert.deepEqual(both, { kind: 'any', guards: [stopsOnSure, failed('gather'), failed('judge')] });
  assert.deepEqual(chosenStop({ ...plain, until: both }), sure);
  assert.deepEqual(withStop({ ...plain, until: both }), watch);
  assert.deepEqual(withStop({ ...plain, until: failed('gather') }), failed('gather'));

  // Anything else an author wrote is shown as theirs and not rewritten by reading it.
  const custom = { kind: 'all', guards: [stopsOnSure, { kind: 'not', guard: failed('gather') }] };
  assert.equal(chosenStop({ ...plain, until: custom }), 'custom');

  const render = (loop: GraphNode) =>
    renderToStaticMarkup(
      createElement(LoopStopField, {
        loop,
        root: { kind: 'seq', name: 'run', children: [loop] },
        onChange: () => {},
      })
    );
  assert.match(render(plain), /Never: run every round.*Judge · status is sure.*need_more/s);
  assert.match(
    render({ ...plain, until: both }),
    /<option value="[^"]*" selected="">Judge · status is sure/
  );
  assert.match(render({ ...plain, until: custom }), /selected="">On a custom condition/);
  // Nothing inside decides anything yet: the control says how to get there, with no reviewer.
  const undecided = { ...plain, body: { kind: 'step', name: 'gather' } };
  assert.match(render(undecided), /disabled=""/);
  assert.match(render(undecided), /Only a read-only step returns one/);
  assert.doesNotMatch(render(undecided), /review/i);
  const silent = { ...plain, body: { kind: 'verifier', name: 'judge', signals: {} } };
  assert.match(render(silent), /Open Judge and use &quot;Add outcome&quot;/);

  // A loop that a path inside can complete does end sooner, and says so instead of "never".
  const leaves = {
    ...plain,
    body: {
      kind: 'seq',
      name: 'round',
      children: [...body.children, { kind: 'succeed', name: 'ok' }],
    },
  };
  assert.match(render(leaves), /selected="">When a path inside completes the run/);
  assert.doesNotMatch(render(leaves), /Never: run every round/);

  // Where running out of rounds fails the run, "never" is not offered beside a chosen outcome.
  const strict: GraphNode = { ...plain, until: stopsOnSure };
  const root: GraphNode = {
    kind: 'seq',
    name: 'run',
    children: [
      strict,
      {
        kind: 'choice',
        name: 'after',
        branches: [
          {
            when: {
              kind: 'in',
              value: { name: 'dig', source: 'group', field: 'terminated' },
              labels: ['exhausted'],
            },
            node: { kind: 'fail', name: 'gave_up', reason: 'gave_up' },
          },
        ],
        otherwise: { kind: 'succeed', name: 'done' },
      },
    ],
  };
  assert.equal(limitFails(root, strict), true);
  assert.equal(limitFails({ kind: 'seq', name: 'run', children: [strict] }, strict), false);
  const markup = renderToStaticMarkup(
    createElement(LoopStopField, { loop: strict, root, onChange: () => {} })
  );
  assert.doesNotMatch(markup, /Never: run every round/);
  assert.match(markup, /If the rounds run out first, the run fails/);

  // A negated test reads the other way round: failing unless the rounds ran out leaves "never"
  // as the way to avoid it, and failing unless the loop stopped early does fail at the limit.
  const after = (root.children as GraphNode[])[1];
  const unless = (label: string): GraphNode => ({
    ...root,
    children: [
      strict,
      {
        ...after,
        branches: [
          {
            when: {
              kind: 'not',
              guard: {
                kind: 'in',
                value: { name: 'dig', source: 'group', field: 'terminated' },
                labels: [label],
              },
            },
            node: { kind: 'fail', name: 'gave_up', reason: 'gave_up' },
          },
        ],
      },
    ],
  });
  assert.equal(limitFails(unless('exhausted'), strict), false);
  assert.equal(limitFails(unless('converged'), strict), true);
  assert.match(
    renderToStaticMarkup(
      createElement(LoopStopField, { loop: strict, root: unless('exhausted'), onChange: () => {} })
    ),
    /Never: run every round/
  );
});
