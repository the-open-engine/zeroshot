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

test('a review that rejected is not folded as passed, even when it also accepted', () => {
  const review = (node: string, signals: Record<string, string>) => ({
    message: JSON.stringify({ signals, diagnostic: `${node} notes` }),
    execution: { node, execution: node },
  });
  const markup = renderToStaticMarkup(
    createElement(RunFailureDetails, {
      context: {
        verifiers: [
          review('style', { verdict: 'accepted' }),
          review('mixed', { style: 'accepted', tests: 'rejected' }),
        ],
      },
      openLog: () => {},
      hasLog: () => true,
    })
  );
  assert.equal(markup.match(/failure-diagnostic passed/g)?.length, 1);
  assert.ok(markup.indexOf('Mixed') < markup.indexOf('Style'), 'the rejecting review leads');
});
