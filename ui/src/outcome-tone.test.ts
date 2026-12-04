import assert from 'node:assert/strict';
import test from 'node:test';
import type { GraphNode } from './domain';
import { outcomeTone } from './outcome-tone';

const step = (name: string): GraphNode => ({ kind: 'step', name });
const seq = (name: string, ...nodes: GraphNode[]): GraphNode => ({
  kind: 'seq',
  name,
  children: nodes,
});
const fail = (name: string): GraphNode => ({ kind: 'fail', name, reason: name });
const done = (name = 'done'): GraphNode => ({ kind: 'succeed', name });
const is = (name: string, field: string, ...labels: string[]) => ({
  kind: 'in',
  value: { name, source: 'signal', field },
  labels,
});
const errored = (name: string) => ({
  kind: 'in',
  value: { name, source: 'error', field: null },
  labels: ['crash', 'timeout'],
});
const choice = (name: string, branches: [any, GraphNode][], otherwise: GraphNode): GraphNode => ({
  kind: 'choice',
  name,
  branches: branches.map(([when, node]) => ({ when, node })),
  otherwise,
});
const loop = (name: string, until: any, body: GraphNode): GraphNode => ({
  kind: 'loop',
  name,
  until,
  maxIterations: 3,
  body,
});

test('a loop that repeats until a step says so gives that outcome its tone, whatever it is called', () => {
  const root = seq(
    'run',
    loop('research', is('gather', 'status', 'sure'), seq('round', step('gather'), step('note'))),
    done()
  );
  assert.equal(outcomeTone(root, 'gather', { status: 'sure' }), 'met');
  assert.equal(outcomeTone(root, 'gather', { status: 'need_more' }), 'unmet');
  // The loop does not wait for this step.
  assert.equal(outcomeTone(root, 'note', { status: 'sure' }), undefined);
  assert.equal(outcomeTone(root, 'gather', {}), undefined);
  assert.equal(outcomeTone(root, 'gather', undefined), undefined);
});

test('a loop that completes the run from inside reads the same as one with a condition', () => {
  const root = seq(
    'run',
    loop(
      'change_loop',
      null,
      seq(
        'round',
        step('worker'),
        { kind: 'par', name: 'checks', branches: [step('tests'), step('style')] },
        choice(
          'result',
          [
            [{ kind: 'any', guards: [errored('tests'), errored('style')] }, fail('check_failed')],
            [
              {
                kind: 'all',
                guards: [is('tests', 'result', 'green'), is('style', 'result', 'clean')],
              },
              done(),
            ],
          ],
          step('retry_notes')
        )
      )
    ),
    fail('attempts_exhausted')
  );
  assert.equal(outcomeTone(root, 'tests', { result: 'green' }), 'met');
  assert.equal(outcomeTone(root, 'tests', { result: 'red' }), 'unmet');
  assert.equal(outcomeTone(root, 'style', { result: 'clean' }), 'met');
  assert.equal(outcomeTone(root, 'worker', { result: 'green' }), undefined);
});

test('an outcome that fails the run is unmet and the others pass the gate', () => {
  const root = seq(
    'run',
    step('scan'),
    choice(
      'gate',
      [[is('scan', 'risk', 'blocked'), fail('blocked')]],
      seq('go_on', step('ship'), done())
    )
  );
  assert.equal(outcomeTone(root, 'scan', { risk: 'blocked' }), 'unmet');
  assert.equal(outcomeTone(root, 'scan', { risk: 'low' }), 'met');
  assert.equal(outcomeTone(root, 'scan', { risk: 'medium' }), 'met');
});

test('where anything else fails the run, the outcomes that go on are met', () => {
  const root = seq(
    'run',
    step('check'),
    choice(
      'gate',
      [[is('check', 'answer', 'yes', 'mostly'), seq('go_on', step('ship'), done())]],
      fail('stopped')
    )
  );
  assert.equal(outcomeTone(root, 'check', { answer: 'mostly' }), 'met');
  assert.equal(outcomeTone(root, 'check', { answer: 'no' }), 'unmet');
});

test('outcomes the graph only routes on have no tone', () => {
  const root = seq(
    'run',
    step('triage'),
    choice(
      'route',
      [
        [is('triage', 'kind', 'bug'), seq('bug', step('fix'), done('fixed'))],
        [is('triage', 'kind', 'question'), seq('question', step('answer'), done('answered'))],
        [is('triage', 'kind', 'spam'), done('ignored')],
      ],
      seq('other', step('escalate'), done('escalated'))
    )
  );
  for (const kind of ['bug', 'question', 'spam', 'other'])
    assert.equal(outcomeTone(root, 'triage', { kind }), undefined, kind);
});

test('a route that also has a failing way keeps its other ways without a tone', () => {
  const root = seq(
    'run',
    step('triage'),
    choice(
      'route',
      [
        [is('triage', 'kind', 'spam'), fail('spam')],
        [is('triage', 'kind', 'bug'), seq('bug', step('fix'), done('fixed'))],
      ],
      seq('other', step('answer'), done('answered'))
    )
  );
  assert.equal(outcomeTone(root, 'triage', { kind: 'spam' }), 'unmet');
  assert.equal(outcomeTone(root, 'triage', { kind: 'bug' }), undefined);
  assert.equal(outcomeTone(root, 'triage', { kind: 'feature' }), undefined);
});

test('a negated test is not read as its opposite', () => {
  const root = seq(
    'run',
    loop(
      'again',
      { kind: 'not', guard: is('probe', 'state', 'busy') },
      seq('round', step('probe'))
    ),
    done()
  );
  assert.equal(outcomeTone(root, 'probe', { state: 'busy' }), undefined);
  assert.equal(outcomeTone(root, 'probe', { state: 'idle' }), undefined);
});

test('the words of the built-in review templates need no special case', () => {
  const root = seq(
    'run',
    loop(
      'review',
      is('reviewer', 'verdict', 'accepted'),
      seq('round', step('developer'), { kind: 'verifier', name: 'reviewer' })
    ),
    done()
  );
  assert.equal(outcomeTone(root, 'reviewer', { verdict: 'accepted' }), 'met');
  assert.equal(outcomeTone(root, 'reviewer', { verdict: 'rejected' }), 'unmet');
});
