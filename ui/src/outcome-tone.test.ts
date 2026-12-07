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

test('a decision takes its first open way: a later way that fails is not reached', () => {
  const route = (first: any) =>
    seq(
      'run',
      step('triage'),
      step('billing'),
      choice(
        'route',
        [
          [first, seq('reply', step('answer'))],
          [is('triage', 'kind', 'unsure', 'spam'), fail('dropped')],
        ],
        seq('other', step('escalate'))
      )
    );
  // "unsure" goes down the first way, so the failing way after it says nothing about it.
  const root = route(is('triage', 'kind', 'question', 'unsure'));
  assert.equal(outcomeTone(root, 'triage', { kind: 'unsure' }), undefined);
  assert.equal(outcomeTone(root, 'triage', { kind: 'spam' }), 'unmet');
  // A first way that also waits for another step may stay shut: the failing way can be reached.
  const shared = route({
    kind: 'all',
    guards: [is('triage', 'kind', 'question', 'unsure'), is('billing', 'state', 'paid')],
  });
  assert.equal(outcomeTone(shared, 'triage', { kind: 'unsure' }), 'unmet');
  // One part of an "any" that holds opens the way whatever the other parts wait for, and a
  // negated test opens it by what the outcome is not.
  const either = route({
    kind: 'any',
    guards: [is('triage', 'kind', 'question', 'unsure'), is('billing', 'state', 'paid')],
  });
  assert.equal(outcomeTone(either, 'triage', { kind: 'unsure' }), undefined);
  assert.equal(outcomeTone(either, 'triage', { kind: 'spam' }), 'unmet');
  const unless = route({ kind: 'not', guard: is('triage', 'kind', 'spam') });
  assert.equal(outcomeTone(unless, 'triage', { kind: 'unsure' }), undefined);
  assert.equal(outcomeTone(unless, 'triage', { kind: 'spam' }), 'unmet');
  // The ways after the open one still say what the decision was waiting for: a round that goes
  // on to more work, where another outcome would have completed the run, has to come again.
  const rounds = (...first: string[]) =>
    seq(
      'run',
      loop(
        'poll',
        null,
        seq(
          'round',
          step('probe'),
          choice(
            'ready',
            [
              [is('probe', 'state', ...first), seq('wait', step('pause'))],
              [is('probe', 'state', 'ready'), done()],
            ],
            seq('other', step('report'))
          )
        )
      )
    );
  assert.equal(outcomeTone(rounds('busy'), 'probe', { state: 'busy' }), 'unmet');
  assert.equal(outcomeTone(rounds('busy'), 'probe', { state: 'ready' }), 'met');
  // Where "ready" opens the first way as well, the way that completes the run is never taken.
  assert.equal(outcomeTone(rounds('busy', 'ready'), 'probe', { state: 'ready' }), 'unmet');
  // A later way that waits for another step says nothing about this one's outcome.
  const others = seq(
    'run',
    loop(
      'poll',
      null,
      seq(
        'round',
        step('probe'),
        step('judge'),
        choice(
          'ready',
          [
            [is('probe', 'state', 'busy'), seq('wait', step('pause'))],
            [is('judge', 'verdict', 'done'), done()],
          ],
          seq('other', step('report'))
        )
      )
    )
  );
  assert.equal(outcomeTone(others, 'probe', { state: 'busy' }), undefined);
});

test('a negated test reads the other way round', () => {
  const root = seq(
    'run',
    loop(
      'again',
      { kind: 'not', guard: is('probe', 'state', 'busy') },
      seq('round', step('probe'))
    ),
    done()
  );
  // The loop stops once the probe is no longer busy.
  assert.equal(outcomeTone(root, 'probe', { state: 'busy' }), 'unmet');
  assert.equal(outcomeTone(root, 'probe', { state: 'idle' }), 'met');
});

test('every part of a combined condition counts, not just one of them', () => {
  const both = { kind: 'all', guards: [is('review', 'code', 'ok'), is('review', 'tests', 'ok')] };
  const root = seq('run', loop('rounds', both, seq('round', step('work'), step('review'))), done());
  assert.equal(outcomeTone(root, 'review', { code: 'ok', tests: 'ok' }), 'met');
  // One part fails, so the loop goes round again.
  assert.equal(outcomeTone(root, 'review', { code: 'ok', tests: 'bad' }), 'unmet');

  // The same as a gate: anything but both parts passing fails the run.
  const gate = seq('run', step('review'), choice('gate', [[both, step('ship')]], fail('stop')));
  assert.equal(outcomeTone(gate, 'review', { code: 'ok', tests: 'bad' }), 'unmet');
  assert.equal(outcomeTone(gate, 'review', { code: 'ok', tests: 'ok' }), 'met');

  // Two of three checks must pass.
  const most = {
    kind: 'k_of_n',
    count: 2,
    values: ['a', 'b', 'c'].map((field) => ({ name: 'review', source: 'signal', field })),
    labels: ['ok'],
  };
  const vote = seq('run', loop('rounds', most, seq('round', step('review'))), done());
  assert.equal(outcomeTone(vote, 'review', { a: 'ok', b: 'bad', c: 'ok' }), 'met');
  assert.equal(outcomeTone(vote, 'review', { a: 'ok', b: 'bad', c: 'bad' }), 'unmet');

  // Another step's part is that step's to decide: this step did its part.
  const pair = { kind: 'all', guards: [is('left', 'state', 'ok'), is('right', 'state', 'ok')] };
  const two = seq(
    'run',
    step('left'),
    step('right'),
    choice('gate', [[pair, step('ship')]], fail('stop'))
  );
  assert.equal(outcomeTone(two, 'left', { state: 'ok' }), 'met');
  assert.equal(outcomeTone(two, 'right', { state: 'bad' }), 'unmet');
});

test('a check that fails the run on a step error after a decision gives the route no tone', () => {
  // The editor writes such a check after a decision: "urgent and paging failed" fails the run.
  const urgent = is('triage', 'kind', 'urgent');
  const root = seq(
    'run',
    step('triage'),
    { kind: 'choice', name: 'route', branches: [{ when: urgent, node: step('page') }] },
    choice(
      'on_error',
      [[{ kind: 'all', guards: [urgent, errored('page')] }, fail('worker_failed')]],
      seq('continuation', done())
    )
  );
  assert.equal(outcomeTone(root, 'triage', { kind: 'urgent' }), undefined);
  assert.equal(outcomeTone(root, 'triage', { kind: 'normal' }), undefined);

  // Where the outcome alone is enough to fail the run, it keeps its tone.
  const stop = is('check', 'state', 'stop');
  const gate = (failure: unknown) =>
    seq(
      'run',
      step('check'),
      choice('gate', [[{ kind: 'any', guards: [stop, failure] }, fail('stopped')]], done())
    );
  for (const failure of [
    errored('check'),
    {
      kind: 'in',
      value: { name: 'rounds', source: 'group', field: 'terminated' },
      labels: ['exhausted'],
    },
  ]) {
    assert.equal(outcomeTone(gate(failure), 'check', { state: 'stop' }), 'unmet');
    assert.equal(outcomeTone(gate(failure), 'check', { state: 'go' }), 'met');
  }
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
