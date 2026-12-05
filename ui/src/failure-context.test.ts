import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { RunFailureDetails } from './RunFailureDetails';
import { validFailureContext } from './failure-context';
import { validateFailureContext } from './history-contract';

test('native optional failure fields use their defaults through validation and rendering', () => {
  const context = { primary: { message: 'Runtime failed' } };
  assert.ok(validFailureContext(context));
  validateFailureContext(context, 'v2:0');
  const markup = renderToStaticMarkup(
    createElement(RunFailureDetails, {
      context,
      openLog: () => assert.fail('no cursor was supplied'),
      hasLog: () => false,
    })
  );
  assert.match(markup, /Runtime failed/);
  assert.doesNotMatch(markup, /Recorded failures|Additional failure details/);
  assert.deepEqual(
    context,
    { primary: { message: 'Runtime failed' } },
    'raw evidence is unchanged'
  );
});

test('unhandled worker cause is visible as the primary failure', () => {
  const context = { primary: { message: 'Node worker failed with unhandled error: crash' } };
  validateFailureContext(context, 'v2:9');
  const markup = renderToStaticMarkup(
    createElement(RunFailureDetails, { context, openLog: () => {}, hasLog: () => false })
  );
  assert.match(markup, /Failure<\/h3>/);
  assert.match(markup, /worker.*unhandled.*crash/);
});

test('verifier evidence renders step names, decisions, nested paths, loop rounds and retained cursors', () => {
  const context = {
    verifiers: [
      {
        message: '{"signals":{"readiness":"revise"},"diagnostic":"missing test"}',
        execution: { node: 'assessor', execution: 'stable-id', mapIndices: [1, 2] },
        cursor: 'v2:7',
      },
    ],
    exhaustedLoops: [{ node: 'refinement', completedIterations: 3, mapIndices: [1] }],
  };
  validateFailureContext(context, 'v2:9');
  const markup = renderToStaticMarkup(
    createElement(RunFailureDetails, { context, openLog: () => {}, hasLog: () => true })
  );
  assert.match(markup, /Last results/);
  assert.match(markup, /Assessor\[1\]\[2\]/);
  assert.match(markup, /Revise/);
  assert.match(markup, /missing test/);
  assert.match(markup, /Refinement\[1\]/);
  assert.match(markup, /limit of 3 rounds/);
  assert.match(markup, /View log/);
  assert.doesNotMatch(markup, /Recorded failures/);
  assert.throws(() => validateFailureContext(context, 'v2:6'));
  for (const mapIndices of [[-1], [1.5], ['1']]) {
    assert.equal(
      validFailureContext({
        verifiers: [
          { message: 'detail', execution: { node: 'assessor', execution: 'id', mapIndices } },
        ],
      }),
      false
    );
  }
  assert.equal(
    validFailureContext({ exhaustedLoops: [{ node: 'refinement', completedIterations: 0 }] }),
    false
  );
  assert.equal(validFailureContext({ verifiers: Array(6).fill({ message: 'detail' }) }), false);
});

test('a failed command leads with its error output, whichever way the record labels it', () => {
  const render = (message: string) =>
    renderToStaticMarkup(
      createElement(RunFailureDetails, {
        context: { verifiers: [{ message, execution: { node: 'deliver', execution: 'id' } }] },
        openLog: () => {},
        hasLog: () => true,
      })
    );
  const local = render('command: git add\nstdout:\n\nstderr:\nadd is blocked');
  assert.match(local, /<p class="failure-error">add is blocked<\/p>/);
  const hosted = render(
    'command: gh api\nstderr (truncated=false):\ngh: query failed\nstdout (truncated=false):\n[]'
  );
  assert.match(hosted, /<p class="failure-error">gh: query failed<\/p>/);
  assert.doesNotMatch(render('no command ran'), /failure-error/);
});

test('a result the graph was waiting for folds away, whatever the graph calls it', () => {
  const is = (name: string, label: string) => ({
    kind: 'in',
    value: { name, source: 'signal', field: 'state' },
    labels: [label],
  });
  // Two checks decide in their own words; the run goes on only when both say so.
  const root = {
    kind: 'seq',
    name: 'run',
    children: [
      { kind: 'step', name: 'tests' },
      { kind: 'step', name: 'style' },
      {
        kind: 'choice',
        name: 'gate',
        branches: [
          {
            when: { kind: 'all', guards: [is('tests', 'green'), is('style', 'clean')] },
            node: { kind: 'succeed', name: 'done' },
          },
        ],
        otherwise: { kind: 'fail', name: 'stopped', reason: 'stopped' },
      },
    ],
  };
  const result = (node: string, state: string, diagnostic: string) => ({
    message: JSON.stringify({ signals: { state }, diagnostic }),
    execution: { node, execution: node },
  });
  const context = {
    verifiers: [result('tests', 'green', 'all 40 pass'), result('style', 'untidy', 'line 3')],
  };
  const render = (graph?: typeof root) =>
    renderToStaticMarkup(
      createElement(RunFailureDetails, {
        context,
        root: graph,
        openLog: () => {},
        hasLog: () => false,
      })
    );
  const markup = render(root);
  // The result that stopped the run comes first and stays open; the other is one line.
  assert.ok(markup.indexOf('Style') < markup.indexOf('Tests'));
  assert.match(markup, /<details class="failure-diagnostic passed"><summary><strong>Tests/);
  assert.doesNotMatch(markup, /<details class="failure-diagnostic passed"><summary><strong>Style/);
  // Without the graph nothing is guessed from the words.
  assert.doesNotMatch(render(), /failure-diagnostic passed/);
});
