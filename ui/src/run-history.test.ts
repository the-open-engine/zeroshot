import test from 'node:test';
import { projectOutcome } from './run-story';
import type { ControlRecord } from './control-history';
import assert from 'node:assert/strict';
import {
  currentInvocation,
  historyMoments,
  nextReplayPosition,
  nodeReplayPositions,
  invocationLabel,
  observedRoutes,
  projectHistory,
  requestStanding,
  suspensionStatus,
  type HistoryEvent,
  type Outcome,
  type Reference,
} from './run-history';
import type { Document, GraphNode } from './domain';

const step = (name: string): GraphNode => ({ name, kind: 'step' });
const sequence = (name: string, ...children: GraphNode[]): GraphNode => ({
  name,
  kind: 'seq',
  children,
});
function document(root = sequence('run', step('worker'))): Document {
  return {
    name: 'test-run',
    graph: { profile: 'full-v1', initialInput: { kind: 'null' }, policy: {}, root },
    runtime: { harness: 'codex', provider: 'openai', size: 'small', nodes: {} },
  };
}
const ref = (node = 'worker', execution = '1', nodeInstance = '1'): Reference => ({
  node,
  execution,
  nodeInstance,
  runId: 'test-run',
});
function events(...values: HistoryEvent['event'][]): HistoryEvent[] {
  return values.map((event, index) => ({ cursor: `v2:${index + 1}`, event }));
}
function start(reference = ref(), attempt = 1, mapIndices: number[] = []): HistoryEvent['event'] {
  return {
    kind: 'node_started',
    reference,
    occurrence: { node: reference.node, mapIndices },
    attempt,
    input: { request: `Work ${reference.execution}` },
  };
}
function complete(
  reference = ref(),
  outcome: Outcome = { status: 'verified', output: null }
): HistoryEvent['event'] {
  return { kind: 'node_completed', completion: { reference, outcome } };
}
const log = (execution: string | null, line: string): HistoryEvent['event'] => ({
  kind: 'safe_log',
  execution,
  stream: 'output',
  line,
  timestamp: 1789000000000,
});
const success: HistoryEvent['event'] = {
  kind: 'terminal',
  result: { status: 'succeeded', output: { report: 'report.md' } },
};

// Projection is always reconstructed from the selected prefix, including when seeking backwards.
test('replay before, during and after a run never exposes future inputs, outcomes or transcripts', () => {
  const doc = document();
  const history = events(
    { kind: 'run_started' },
    start(),
    log('1', 'Working'),
    complete(ref(), { status: 'verified', output: { report: 'report.md' } }),
    log('1', 'Output drained after completion'),
    success
  );
  const before = projectHistory(doc, history, -1);
  assert.equal(before.invocations.length, 0);
  assert.equal(before.terminal, undefined);
  assert.equal(before.nodes.worker.state, 'idle');
  const finished = projectHistory(doc, history, 5);
  assert.equal(finished.terminal?.status, 'succeeded');
  assert.equal(finished.invocations[0].logs.length, 2);
  assert.equal(finished.invocations[0].end, 3);
  const earlier = projectHistory(doc, history, 1);
  assert.equal(earlier.invocations[0].state, 'running');
  assert.equal(earlier.invocations[0].outcome, undefined);
  assert.deepEqual(earlier.invocations[0].logs, []);
  assert.equal(earlier.terminal, undefined);
  assert.equal(earlier.invocations[0].end, undefined);
  const completed = projectHistory(doc, history, 3);
  assert.deepEqual(
    completed.invocations[0].logs.map((item) => item.text),
    ['Working']
  );
  assert.equal(completed.terminal, undefined);
  assert.equal(
    finished.invocations[0].logs.length,
    2,
    'seeking does not mutate a prior projection'
  );
});

test('loop visits, retries and map item occurrences retain independent identities and labels', () => {
  const doc = document(
    sequence('run', {
      kind: 'loop',
      name: 'review_rounds',
      body: { kind: 'map', name: 'items', body: step('worker') },
    })
  );
  const history = events(
    start(ref('worker', '1', '10'), 1, [0]),
    complete(ref('worker', '1', '10'), { status: 'error', code: 'crash' }),
    start(ref('worker', '2', '10'), 2, [0]),
    complete(ref('worker', '2', '10')),
    start(ref('worker', '3', '11'), 1, [1]),
    complete(ref('worker', '3', '11')),
    start(ref('worker', '4', '10'), 1, [0]),
    log('4', 'New round'),
    start(ref('worker', '5', '12'), 1, [1, 2])
  );
  const projection = projectHistory(doc, history, history.length - 1);
  assert.deepEqual(
    projection.invocations.map(({ id, instance, visit, attempt }) => [
      id,
      instance,
      visit,
      attempt,
    ]),
    [
      ['1', '10', 1, 1],
      ['2', '10', 1, 2],
      ['3', '11', 1, 1],
      ['4', '10', 2, 1],
      ['5', '12', 1, 1],
    ]
  );
  assert.equal(invocationLabel(projection.invocations[1], doc), 'Item 1 · Visit 1 · Attempt 2');
  assert.equal(invocationLabel(projection.invocations[3], doc), 'Item 1 · Visit 2');
  assert.equal(
    invocationLabel(projection.invocations[4], doc),
    'Map 1, item 2 · Map 2, item 3 · Visit 1'
  );
  assert.deepEqual(projection.invocations[1].logs, []);
  assert.equal(projection.invocations[3].logs[0].text, 'New round');
});

test('verifier rejection is a completed review, while an error is an execution failure', () => {
  const doc = document(sequence('run', { kind: 'verifier', name: 'review' }, step('repair')));
  const history = events(
    start(ref('review')),
    complete(ref('review'), {
      status: 'verifier',
      signals: { verdict: 'rejected' },
      diagnostic: { findings: ['Missing source'] },
    }),
    start(ref('repair', '2', '2')),
    complete(ref('repair', '2', '2'), {
      status: 'error',
      code: 'crash',
      reason: 'execution_failed',
    })
  );
  const projection = projectHistory(doc, history, 3);
  assert.equal(projection.nodes.review.state, 'succeeded');
  assert.equal(projection.nodes.review.detail, 'Verdict: rejected');
  assert.equal(projection.nodes.repair.state, 'failed');
  assert.equal(
    projection.terminal,
    undefined,
    'a worker error alone is not a fabricated terminal event'
  );
});

test('groups do not claim completion or failure from incomplete descendant activity', () => {
  const parallel: GraphNode = {
    kind: 'par',
    name: 'parallel',
    branches: [step('first'), step('second')],
  };
  const doc = document(
    sequence(
      'run',
      parallel,
      { kind: 'loop', name: 'rounds', body: step('review') },
      { kind: 'succeed', name: 'finished' }
    )
  );
  const history = events(
    start(ref('first')),
    complete(ref('first')),
    start(ref('review', '2', '2')),
    complete(ref('review', '2', '2'), { status: 'error', code: 'crash' }),
    success
  );
  const active = projectHistory(doc, history, 0);
  assert.equal(active.nodes.parallel.state, 'running');
  const partlyDone = projectHistory(doc, history, 1);
  assert.equal(partlyDone.nodes.first.state, 'succeeded');
  assert.equal(partlyDone.nodes.second.state, 'idle');
  assert.deepEqual(partlyDone.nodes.parallel, { state: 'recorded', count: 1 });
  assert.deepEqual(partlyDone.nodes.run, { state: 'recorded', count: 1 });
  assert.equal(
    partlyDone.nodes.finished,
    undefined,
    'terminal nodes do not have recorded dispatches'
  );
  const failedReview = projectHistory(doc, history, 3);
  assert.equal(failedReview.nodes.review.state, 'failed');
  assert.deepEqual(
    failedReview.nodes.rounds,
    { state: 'recorded', count: 1 },
    'a retry may still follow'
  );
  assert.equal(projectHistory(doc, history, 4).nodes.run.state, 'succeeded');
});

test('root failure follows its recorded terminal reason even when all workers succeeded', () => {
  const doc = document();
  const history = events(start(), complete(), {
    kind: 'terminal',
    result: { status: 'failed', reason: 'review_budget_exhausted' },
  });
  const projection = projectHistory(doc, history, 2);
  assert.equal(projection.nodes.worker.state, 'succeeded');
  assert.equal(projection.nodes.run.state, 'failed');
  assert.deepEqual(projection.terminal, { status: 'failed', reason: 'review_budget_exhausted' });
  assert.equal(projectHistory(doc, history, 1).terminal, undefined);
});

test('voiding one parallel execution neither completes peers nor conflates stopped with failed', () => {
  const doc = document(
    sequence('run', { kind: 'par', name: 'race', branches: [step('first'), step('second')] })
  );
  const history = events(start(ref('first')), start(ref('second', '2', '2')), {
    kind: 'execution_voided',
    reference: ref('second', '2', '2'),
    reason: 'parallel_join',
  });
  const projection = projectHistory(doc, history, 2);
  assert.equal(projection.nodes.first.state, 'running');
  assert.equal(projection.nodes.second.state, 'skipped');
  assert.equal(projection.nodes.race.state, 'running');
  assert.equal(projection.invocations[1].reason, 'parallel_join');
});

test('execution references preserve integers larger than Number.MAX_SAFE_INTEGER and reject rounded numbers', () => {
  const first = ref('worker', '9007199254740992', '18446744073709551614');
  const second = ref('worker', '9007199254740993', '18446744073709551615');
  const history = events(
    start(first),
    complete(first),
    start(second),
    log(second.execution as string, 'Second only')
  );
  const projection = projectHistory(document(), history, 3);
  assert.deepEqual(
    projection.invocations.map(({ id }) => id),
    ['9007199254740992', '9007199254740993']
  );
  assert.equal(projection.invocations[0].logs.length, 0);
  assert.equal(projection.invocations[1].logs[0].text, 'Second only');
  assert.throws(
    () =>
      projectHistory(
        document(),
        events(start({ ...first, execution: Number(first.execution) })),
        0
      ),
    /imprecise execution identity/
  );
});

test('mismatched node, instance or run references never settle a different invocation', () => {
  for (const mismatch of [{ node: 'other' }, { nodeInstance: '2' }, { runId: 'another-run' }]) {
    const history = events(start(), complete({ ...ref(), ...mismatch }));
    assert.equal(projectHistory(document(), history, 1).invocations[0].state, 'running');
  }
  const duplicateCompletion = events(
    start(),
    complete(),
    complete(ref(), { status: 'error', code: 'crash' })
  );
  assert.equal(
    projectHistory(document(), duplicateCompletion, 2).invocations[0].state,
    'succeeded'
  );
});

test('observed routes report only entered branches and never infer an empty terminal branch', () => {
  const choice: GraphNode = {
    kind: 'choice',
    name: 'decision',
    branches: [
      { when: {}, node: sequence('accepted', step('publish')) },
      { when: {}, node: { kind: 'fail', name: 'rejected', reason: 'rejected' } },
    ],
    otherwise: sequence('needs_work', step('repair')),
  };
  const doc = document(sequence('run', choice));
  const history = events(
    start(ref('repair')),
    complete(ref('repair')),
    start(ref('publish', '2', '2'))
  );
  assert.deepEqual(observedRoutes(choice, projectHistory(doc, history, -1).invocations), []);
  assert.deepEqual(observedRoutes(choice, projectHistory(doc, history, 1).invocations), [
    { name: 'needs_work', label: 'Otherwise', count: 1, first: 0 },
  ]);
  assert.deepEqual(
    observedRoutes(choice, projectHistory(doc, history, 2).invocations).map(({ name }) => name),
    ['needs_work', 'accepted']
  );
});

test('timeline includes trailing output without manufacturing a completion checkpoint', () => {
  const history = events(
    { kind: 'run_started' },
    start(),
    log('1', 'Work'),
    complete(),
    log('1', 'Final drained output')
  );
  const moments = historyMoments(history);
  assert.deepEqual(
    moments.map(({ index }) => index),
    [-1, 0, 1, 3, 4]
  );
  assert.equal(moments.at(-1)?.label, 'Latest recorded output');
  assert.deepEqual(historyMoments([]), [{ index: -1, cursor: 'v2:0', label: 'Before the run' }]);
});

test('a paused log cursor stays exact as new live logs and lifecycle events arrive', () => {
  const history = events(start(), log('1', 'First message'));
  const expanded = events(
    start(),
    log('1', 'First message'),
    log('1', 'Later message'),
    complete(),
    success
  );
  const before = historyMoments(history, 1).find((moment) => moment.index === 1)!;
  const after = historyMoments(expanded, 1).find((moment) => moment.index === 1)!;
  assert.equal(before.cursor, after.cursor);
  const pinned = projectHistory(document(), expanded, after.index);
  assert.equal(pinned.invocations[0].state, 'running');
  assert.deepEqual(
    pinned.invocations[0].logs.map((log) => log.text),
    ['First message']
  );
  assert.equal(pinned.terminal, undefined);
  assert.deepEqual(
    historyMoments(expanded, 3).map((moment) => moment.index),
    [-1, 0, 3, 4]
  );
});

test('node replay follows every visit and skips checkpoints with no activity in its scope', () => {
  const doc = document(
    sequence(
      'run',
      {
        kind: 'loop',
        name: 'reviews',
        body: step('review'),
      },
      step('worker'),
      step('unreached')
    )
  );
  const history = events(
    { kind: 'run_started' },
    start(ref('review', '1')),
    complete(ref('review', '1'), { status: 'verified', signals: { verdict: 'reject' } }),
    start(ref('worker', '2')),
    complete(ref('worker', '2')),
    start(ref('review', '3')),
    complete(ref('review', '3'), { status: 'verified', signals: { verdict: 'accept' } }),
    success
  );
  const moments = historyMoments(history);
  const scope = nodeReplayPositions(doc, moments, history, 'review');
  assert.deepEqual(scope, [2, 3, 6, 7]);
  assert.deepEqual(nodeReplayPositions(doc, moments, history, 'reviews'), scope);
  assert.deepEqual(nodeReplayPositions(doc, moments, history, 'run'), [0, 1, 2, 3, 4, 5, 6, 7, 8]);
  assert.deepEqual(nodeReplayPositions(doc, moments, history, 'unreached'), []);
  assert.deepEqual(nodeReplayPositions(doc, moments, history, 'missing'), []);
  assert.deepEqual(nodeReplayPositions(doc, historyMoments([]), [], 'run'), []);
  const first = projectHistory(doc, history, moments[scope[0]].index).invocations;
  assert.equal(first.length, 1);
  assert.equal(first[0].state, 'running');
  assert.equal(first[0].outcome, undefined);
  assert.equal(nextReplayPosition(0, moments.length, scope), 2);
  assert.equal(nextReplayPosition(3, moments.length, scope), 6);
  assert.equal(nextReplayPosition(4, moments.length, scope), 6);
  assert.equal(nextReplayPosition(7, moments.length, scope), undefined);
  assert.equal(nextReplayPosition(3, moments.length), 4);
  assert.equal(nextReplayPosition(8, moments.length), undefined);
  assert.equal(nextReplayPosition(0, moments.length, []), undefined);
});

test('node replay retains late output and usage without visiting unrelated later activity', () => {
  const doc = document(sequence('run', step('worker'), step('other')));
  const history = events(
    start(),
    complete(),
    log('1', 'Drained after settlement'),
    start(ref('other', '2')),
    complete(ref('other', '2')),
    { kind: 'token_usage_observed', execution: '1', usage: { inputTokens: 4 } }
  );
  const moments = historyMoments(history);
  const scope = nodeReplayPositions(doc, moments, history, 'worker');
  assert.deepEqual(scope, [1, 2, 3, 5]);
  const after = projectHistory(doc, history, moments[scope.at(-1)!].index);
  assert.equal(after.invocations[0].logs[0].text, 'Drained after settlement');
  assert.deepEqual(after.invocations[0].usage, { inputTokens: 4 });
});

test('node replay follows the active event when concurrent items finish out of start order', () => {
  const doc = document({ kind: 'map', name: 'items', body: step('worker') });
  const history = events(
    start(ref('worker', '1', '1'), 1, [0]),
    start(ref('worker', '2', '2'), 1, [1]),
    complete(ref('worker', '1', '1')),
    log('2', 'Still working'),
    { kind: 'token_usage_observed', execution: '1', usage: { inputTokens: 4 } },
    complete(ref('worker', '2', '2')),
    success
  );
  const selected = (index: number) =>
    currentInvocation(projectHistory(doc, history, index).invocations, history, index);
  assert.equal(selected(-1), undefined);
  assert.equal(selected(0)?.id, '1');
  assert.equal(selected(1)?.id, '2');
  assert.equal(selected(1)?.outcome, undefined);
  assert.equal(selected(2)?.id, '1');
  assert.equal(selected(2)?.state, 'succeeded');
  assert.equal(selected(3)?.id, '2');
  assert.equal(selected(4)?.id, '1');
  assert.equal(selected(5)?.id, '2');
  assert.equal(selected(6)?.id, '2');
});

test('system output and usage remain cursor-specific; unavailable usage stays unknown', () => {
  const history = events(
    log(null, 'Preparing'),
    start(),
    { kind: 'token_usage_observed', execution: '1', usage: { inputTokens: 10, outputTokens: 2 } },
    { kind: 'token_usage_observed', execution: '1', usage: { inputTokens: 20, outputTokens: 3 } },
    { kind: 'token_usage_observed', execution: '1', usage: null },
    { kind: 'token_usage_observed', execution: '1', usage: { inputTokens: 4, outputTokens: 5 } }
  );
  const projection = projectHistory(document(), history, 3);
  assert.equal(projection.systemLogs[0].text, 'Preparing');
  assert.deepEqual(projection.invocations[0].usage, { inputTokens: 30, outputTokens: 5 });
  assert.equal(projectHistory(document(), history, 1).invocations[0].usage, undefined);
  assert.equal(projectHistory(document(), history, 5).invocations[0].usage, null);
});

test('node names do not mutate observation object prototypes', () => {
  const doc = document(sequence('run', step('__proto__')));
  const projection = projectHistory(doc, events(start(ref('__proto__'))), 0);
  assert.equal(Object.getPrototypeOf(projection.nodes), null);
  assert.equal(Object.hasOwn(projection.nodes, '__proto__'), true);
  assert.equal(projection.nodes.__proto__.state, 'running');
});

test('a deferred wait supersedes its queued visit without inventing a successful outcome', () => {
  const history = events({ kind: 'run_started' }, start(), {
    kind: 'wait_deferred',
    reference: ref(),
  });
  const controls: ControlRecord[] = [
    { cursor: 'v2:1', node: 'worker', mapIndices: [], visitId: 'wait', state: 'queued' },
    { cursor: 'v2:2', node: 'worker', mapIndices: [], visitId: 'wait', state: 'entered' },
    { cursor: 'v2:3', node: 'worker', mapIndices: [], visitId: 'wait', state: 'stopped' },
  ];
  assert.equal(projectHistory(document(), history, 0, controls).nodes.worker.state, 'queued');
  assert.equal(projectHistory(document(), history, 1, controls).nodes.worker.state, 'running');
  const projection = projectHistory(document(), history, history.length - 1, controls);
  assert.equal(projection.invocations[0].state, 'suspended');
  assert.equal(projection.invocations[0].outcome, undefined);
  assert.equal(projection.invocations[0].end, 2);
  assert.equal(projection.nodes.worker.state, 'suspended');
});

test('durable starts and completions supersede stale queue observations at each cursor', () => {
  const history = events({ kind: 'run_started' }, start(), complete());
  const controls = [
    {
      cursor: 'v2:1',
      node: 'worker',
      mapIndices: [],
      visitId: 'queued-worker',
      state: 'queued' as const,
    },
  ];
  assert.equal(projectHistory(document(), history, 0, controls).nodes.worker.state, 'queued');
  assert.equal(projectHistory(document(), history, 1, controls).nodes.worker.state, 'running');
  assert.equal(projectHistory(document(), history, 2, controls).nodes.worker.state, 'succeeded');
});

test('queued map items preserve failed executions and verifier details', () => {
  const doc = document({
    kind: 'map',
    name: 'items',
    body: { kind: 'verifier', name: 'worker', signals: { verdict: ['rejected'] } },
  });
  const history = events(
    { kind: 'run_started' },
    start(ref(), 1, [0]),
    complete(ref(), { status: 'error', code: 'crash' }),
    start(ref('worker', '2', '2'), 1, [1]),
    complete(ref('worker', '2', '2'), { status: 'verifier', signals: { verdict: 'rejected' } })
  );
  const projection = projectHistory(doc, history, 4, [
    { cursor: 'v2:1', node: 'worker', mapIndices: [2], visitId: 'queued-item', state: 'queued' },
  ]);
  assert.equal(projection.nodes.worker.state, 'failed');
  assert.match(projection.nodes.worker.detail ?? '', /Verdict: rejected/);
  assert.match(projection.nodes.worker.detail ?? '', /1 queued/);
});

test('a queued retry and a stopped unstarted visit supersede prior attempts', () => {
  const log = {
    kind: 'safe_log',
    execution: null,
    stream: 'output',
    line: 'transition',
    timestamp: 1,
  };
  const history = events(
    { kind: 'run_started' },
    start(),
    complete(ref(), { status: 'error', code: 'crash' }),
    log,
    log
  );
  const controls = [
    { cursor: 'v2:1', node: 'worker', mapIndices: [], visitId: 'retry', state: 'queued' as const },
    {
      cursor: 'v2:2',
      node: 'worker',
      mapIndices: [],
      visitId: 'retry',
      state: 'completed' as const,
    },
    { cursor: 'v2:4', node: 'worker', mapIndices: [], visitId: 'retry', state: 'queued' as const },
    { cursor: 'v2:5', node: 'worker', mapIndices: [], visitId: 'retry', state: 'stopped' as const },
  ];
  const pending = projectHistory(document(), history, 3, controls).nodes.worker;
  assert.equal(pending.state, 'queued');
  assert.match(pending.detail ?? '', /1 queued/);
  assert.equal(projectHistory(document(), history, 4, controls).nodes.worker.state, 'skipped');
  assert.equal(
    projectHistory(document(), events(log, log), 1, [
      { ...controls[0], cursor: 'v2:1' },
      { ...controls[3], cursor: 'v2:2' },
    ]).nodes.worker.state,
    'skipped'
  );
});

test('one node projection preserves structural details and authoritative leaf outcomes', () => {
  const doc = document(
    sequence(
      'run',
      {
        kind: 'par',
        name: 'reviews',
        join: { kind: 'any' },
        branches: [step('worker'), step('peer')],
      },
      { kind: 'succeed', name: 'done' }
    )
  );
  const history = events({ kind: 'run_started' }, start(), complete());
  const projection = projectHistory(doc, history, 2, [
    { cursor: 'v2:1', node: 'worker', mapIndices: [], visitId: 'worker', state: 'queued' },
    { cursor: 'v2:2', node: 'reviews', mapIndices: [], visitId: 'reviews', state: 'entered' },
    {
      cursor: 'v2:3',
      node: 'reviews',
      mapIndices: [],
      visitId: 'reviews',
      state: 'completed',
      detail: 'reached',
    },
    {
      cursor: 'v2:3',
      node: 'done',
      mapIndices: [],
      visitId: 'done',
      state: 'succeeded',
      detail: 'Delivered',
    },
  ]);
  assert.equal(projection.nodes.worker.state, 'succeeded');
  assert.equal(projection.nodes.worker.count, 1);
  assert.equal(projection.nodes.worker.countUnit, undefined);
  assert.deepEqual(projection.nodes.reviews, {
    state: 'recorded',
    count: 1,
    countUnit: 'visit',
    detail: 'reached',
  });
  assert.deepEqual(projection.nodes.done, {
    state: 'succeeded',
    count: 1,
    countUnit: 'visit',
    detail: 'Delivered',
  });
  assert.equal(projection.nodes.peer.state, 'idle');
});

test('inbox suspension keeps its occurrence pending until an actual receipt completes it', () => {
  const doc = document();
  const suspension = {
    reason: 'inbox' as const,
    node: 'worker',
    createdAt: 1000,
    inbox: { occurrenceId: 'inbox-visit', warmUntil: 1500, dueAt: 2000 },
  };
  const history = events(
    start(),
    { kind: 'branch_parked', execution: '1' },
    {
      kind: 'suspended',
      suspension,
    }
  );
  const held = projectHistory(doc, history, history.length - 1);
  assert.equal(held.invocations[0].state, 'suspended');
  assert.equal(held.invocations[0].outcome, undefined);
  assert.equal(
    suspensionStatus(suspension),
    'Suspended (inbox) at worker until 1970-01-01T00:00:02.000Z'
  );
  history.push(
    ...events(
      complete(ref(), {
        status: 'verified',
        output: { runId: 'child', requestId: 'request' },
        signals: { inbox: 'received' },
      })
    ).map((record) => ({ ...record, cursor: 'v2:4' }))
  );
  const received = projectHistory(doc, history, history.length - 1);
  assert.equal(received.invocations.length, 1);
  assert.equal(received.invocations[0].outcome?.signals?.inbox, 'received');
});

test('request suspension retains the question and pending execution without a completion', () => {
  const doc = document();
  const history = events(
    start(),
    { kind: 'request_deferred', reference: ref() },
    {
      kind: 'suspended',
      suspension: {
        reason: 'request',
        node: 'worker',
        createdAt: 1000,
        request: {
          id: 'question',
          text: 'Approve?',
          signals: { decision: ['approved', 'rejected'] },
          output: { kind: 'record', fields: {} },
          expiresAt: 2000,
        },
      },
    }
  );
  const projection = projectHistory(doc, history, history.length - 1);
  assert.equal(projection.invocations[0].state, 'suspended');
  assert.equal(projection.invocations[0].outcome, undefined);
});

test('a continued run carries earlier work over and settles the question a person answered', () => {
  const approval: GraphNode = {
    name: 'approval',
    kind: 'verifier',
    worker: 'builtin.request.ask@1',
  };
  const doc = document(sequence('run', step('implement'), approval, step('ship')));
  const question = {
    kind: 'request',
    id: 'q1',
    runId: 'first-run',
    createdAt: 1_000,
    node: 'approval',
    text: 'Approve these changes?',
    signals: { decision: ['approved', 'rejected'] },
    output: { kind: 'record', fields: {} },
    expiresAt: 900_000,
  };
  const held = ref('approval', '2', '2');
  const history = events(
    {
      kind: 'prior_execution',
      execution: {
        execution: '1',
        node_instance: '1',
        occurrence: { node: 'implement', mapIndices: [] },
        attempt: 1,
        input: null,
        state: { Settled: { outcome: { status: 'verified', output: { done: true } } } },
      },
    } as unknown as HistoryEvent['event'],
    {
      kind: 'prior_execution',
      execution: {
        execution: '2',
        node_instance: '2',
        occurrence: { node: 'approval', mapIndices: [] },
        attempt: 1,
        input: { text: 'Approve these changes?' },
        state: 'Active',
      },
    } as unknown as HistoryEvent['event'],
    { kind: 'vector', vector: question },
    {
      kind: 'vector',
      vector: { kind: 'continuation', id: 'c1', createdAt: 8_000, resumedFrom: 'first-run' },
    },
    {
      kind: 'vector',
      vector: {
        kind: 'answer',
        id: 'a1',
        runId: 'second-run',
        createdAt: 7_000,
        requestId: 'q1',
        answer: { signals: { decision: 'approved' }, output: {} },
      },
    },
    complete(
      { ...held, runId: 'second-run' },
      {
        status: 'verifier',
        signals: { decision: 'approved' },
        output: {},
      }
    ),
    start(ref('ship', '3', '3'))
  );
  const projection = projectHistory(doc, history, history.length - 1);
  const [implement, ask, ship] = projection.invocations;
  assert.equal(implement.imported, true);
  assert.equal(implement.state, 'succeeded');
  assert.equal(ask.imported, true);
  assert.equal(ask.state, 'succeeded');
  assert.deepEqual(ask.outcome?.signals, { decision: 'approved' });
  assert.equal(ask.request?.text, 'Approve these changes?');
  assert.deepEqual(ask.request?.resolution, {
    kind: 'answer',
    answeredBy: { kind: 'unknown', displayName: 'Answerer unknown' },
    signals: { decision: 'approved' },
    output: {},
    at: 7_000,
    runId: 'second-run',
  });
  assert.equal(ship.state, 'running');
  assert.deepEqual(projection.handoffs, [{ kind: 'continued', index: 3, from: 'first-run' }]);
  // Carried-over work is context, not a replay stop of its own.
  assert.equal(
    historyMoments(history).some((moment) => moment.label.includes('carried over')),
    false
  );
});

test('a paused run keeps the pending question on the execution that asked it', () => {
  const approval: GraphNode = { name: 'worker', kind: 'verifier', worker: 'builtin.request.ask@1' };
  const doc = document(sequence('run', approval));
  const history = events(
    start(),
    { kind: 'request_deferred', reference: ref() },
    {
      kind: 'suspended',
      suspension: {
        reason: 'request',
        node: 'worker',
        createdAt: 1000,
        request: {
          id: 'question',
          text: 'Approve?',
          signals: { decision: ['approved', 'rejected'] },
          output: { kind: 'record', fields: {} },
          expiresAt: 2000,
        },
      },
    }
  );
  const projection = projectHistory(doc, history, history.length - 1);
  const [ask] = projection.invocations;
  assert.equal(projection.nodes.worker.detail, '“Approve?”');
  assert.equal(ask.state, 'suspended');
  assert.equal(ask.request?.text, 'Approve?');
  assert.equal(ask.request?.createdAt, 1000);
  assert.equal(ask.request?.resolution, undefined);
});

test('a question belongs to the execution that asked, not the first run of its node', () => {
  const approval: GraphNode = { name: 'worker', kind: 'verifier', worker: 'builtin.request.ask@1' };
  const doc = document(sequence('run', approval));
  const asked = (id: string, text: string): HistoryEvent['event'] => ({
    kind: 'vector',
    vector: {
      kind: 'request',
      id,
      runId: 'test-run',
      createdAt: 1000,
      node: 'worker',
      text,
      signals: { decision: ['approved', 'rejected'] },
      output: { kind: 'record', fields: {} },
      expiresAt: 2000,
    },
  });
  const history = events(
    // The first attempt is voided before it asks; its retry asks.
    start(ref('worker', '1', '1')),
    { kind: 'execution_voided', reference: ref('worker', '1', '1'), reason: 'interrupted' },
    start(ref('worker', '2', '1'), 2),
    { kind: 'request_deferred', reference: ref('worker', '2', '1') },
    asked('question', 'Approve?')
  );
  const projection = projectHistory(doc, history, history.length - 1);
  const [voided, retry] = projection.invocations;
  assert.equal(voided.request, undefined);
  assert.equal(retry.request?.text, 'Approve?');
  assert.equal(projection.nodes.worker.detail, '“Approve?”');
});

test('parked map items accept a later completion or cancellation in the same part', () => {
  const first = ref('worker', '1', '1');
  const second = ref('worker', '2', '2');
  const history = events(
    start(first, 1, [0]),
    { kind: 'request_deferred', reference: first },
    {
      kind: 'vector',
      vector: { kind: 'request', id: 'q1', node: 'worker', text: 'Continue?', expiresAt: 9000 },
    },
    { kind: 'branch_parked', execution: '1', node: 'worker' },
    start(second, 1, [1]),
    { kind: 'branch_parked', execution: '2', node: 'worker' },
    complete(second),
    { kind: 'execution_voided', reference: first, reason: 'parallel_loser' }
  );
  const states = (position: number) =>
    projectHistory(document(), history, position).invocations.map((work) => work.state);
  const mixed = projectHistory(document(), history, 4);
  assert.equal(projectOutcome(document(), mixed.invocations, undefined, true).state, 'running');
  assert.deepEqual(states(5), ['suspended', 'suspended']);
  assert.deepEqual(states(6), ['suspended', 'succeeded']);
  assert.deepEqual(states(7), ['skipped', 'succeeded']);
});

test('a successor cancelling a parked question settles the original logical execution', () => {
  const worker = ref();
  const first = events(start(worker), {
    kind: 'branch_parked',
    execution: worker.execution,
    node: worker.node,
  }).map((entry) => ({ ...entry, partId: worker.runId }));
  const successor = { ...worker, runId: 'next' };
  const second = events(
    {
      kind: 'prior_execution',
      execution: {
        execution: worker.execution,
        node_instance: worker.nodeInstance,
        occurrence: { node: worker.node, mapIndices: [] },
        attempt: 1,
        state: 'Active',
      },
    } as unknown as HistoryEvent['event'],
    { kind: 'execution_voided', reference: successor, reason: 'parallel_loser' }
  ).map((entry) => ({ ...entry, partId: successor.runId }));
  const history = [...first, ...second];
  const view = projectHistory(document(), history, history.length - 1);
  assert.equal(view.invocations.length, 1);
  assert.equal(view.invocations[0].state, 'skipped');
  assert.equal(view.invocations[0].reason, 'parallel_loser');
});

test('a carried-over held request waits until this run settles it', () => {
  const approval: GraphNode = { name: 'worker', kind: 'verifier', worker: 'builtin.request.ask@1' };
  const doc = document(sequence('run', approval));
  const history = events({
    kind: 'prior_execution',
    execution: {
      execution: '1',
      node_instance: '1',
      occurrence: { node: 'worker', mapIndices: [] },
      attempt: 1,
      input: { text: 'Approve?' },
      state: 'Active',
    },
  } as unknown as HistoryEvent['event']);
  const [held] = projectHistory(doc, history, 0).invocations;
  assert.equal(held.imported, true);
  assert.equal(held.state, 'suspended');
});

test('a stopped run no longer shows its unanswered question as pending', () => {
  const approval: GraphNode = { name: 'worker', kind: 'verifier', worker: 'builtin.request.ask@1' };
  const doc = document(sequence('run', approval));
  const history = events(
    start(),
    { kind: 'request_deferred', reference: ref() },
    {
      kind: 'vector',
      vector: {
        kind: 'request',
        id: 'question',
        node: 'worker',
        text: 'Approve?',
        signals: {},
        output: { kind: 'record', fields: {} },
        expiresAt: 2000,
      },
    },
    { kind: 'terminal', result: { status: 'stopped' } } as unknown as HistoryEvent['event']
  );
  assert.equal(projectHistory(doc, history, 2).nodes.worker.detail, '“Approve?”');
  const projection = projectHistory(doc, history, history.length - 1);
  assert.equal(projection.invocations[0].request?.text, 'Approve?');
  assert.equal(projection.nodes.worker.detail, undefined);
  // The card no longer reads as waiting: the step was stopped with the run.
  assert.equal(projectHistory(doc, history, 2).nodes.worker.state, 'suspended');
  assert.equal(projection.nodes.worker.state, 'skipped');
});

test('inherited questions recorded before their executions still find them', () => {
  // A continued run's ledger lists inherited vectors first, then the carried-over executions.
  const approval: GraphNode = {
    name: 'approval',
    kind: 'verifier',
    worker: 'builtin.request.ask@1',
  };
  const doc = document(sequence('run', approval));
  const question = (id: string, text: string): HistoryEvent['event'] => ({
    kind: 'vector',
    vector: {
      kind: 'request',
      id,
      runId: 'first-run',
      createdAt: 1000,
      node: 'approval',
      text,
      signals: { decision: ['approved', 'rejected'] },
      output: { kind: 'record', fields: {} },
      expiresAt: 2000,
    },
  });
  const carried = (execution: string, state: unknown): HistoryEvent['event'] =>
    ({
      kind: 'prior_execution',
      execution: {
        execution,
        node_instance: execution,
        occurrence: { node: 'approval', mapIndices: [] },
        attempt: 1,
        input: null,
        state,
      },
    }) as unknown as HistoryEvent['event'];
  const history = events(
    question('q1', 'First?'),
    question('q2', 'Second?'),
    // Voided before it asked; settled after timing out; still held.
    carried('1', { Voided: { reason: 'interrupted' } }),
    carried('2', { Settled: { outcome: { status: 'error', code: 'timeout', output: null } } }),
    carried('3', 'Active')
  );
  const [voided, timedOut, held] = projectHistory(doc, history, history.length - 1).invocations;
  assert.equal(voided.request, undefined);
  assert.equal(timedOut.request?.text, 'First?');
  assert.equal(held.request?.text, 'Second?');
  assert.equal(held.state, 'suspended');
});

test('the status of a suspended run shows a bounded excerpt of its question and keeps the deadline', () => {
  const expiresAt = Date.parse('2026-12-01T08:00:00Z');
  const suspension = (text: string) => ({
    reason: 'request' as const,
    node: 'approval',
    createdAt: expiresAt - 1000,
    request: { id: 'q', text, signals: {}, output: null, expiresAt },
  });
  const status = suspensionStatus(suspension('x'.repeat(600_000)));
  assert.ok(status.length < 200, `${status.length} characters`);
  assert.equal(
    status,
    `Suspended (request) at approval: ${'x'.repeat(60)}… (deadline 2026-12-01T08:00:00.000Z)`
  );
  // The cut falls between characters, never inside a surrogate pair.
  assert.match(suspensionStatus(suspension('🙂'.repeat(100))), new RegExp(`: (🙂){60}… \\(`, 'u'));
  assert.equal(
    suspensionStatus(suspension('Approve?')),
    'Suspended (request) at approval: Approve? (deadline 2026-12-01T08:00:00.000Z)'
  );
});

test('a suspended request stands pending until its run continues or its deadline passes', () => {
  const expiresAt = 2000;
  const suspension = {
    reason: 'request' as const,
    node: 'approval',
    createdAt: 1000,
    request: { id: 'q', text: 'Approve?', signals: {}, output: null, expiresAt },
  };
  const nodes = {
    approval: { state: 'suspended' as const },
    other: { state: 'succeeded' as const },
  };
  const standing = (continued: boolean, now: number) =>
    requestStanding(nodes, suspension, continued, now).approval.request;
  assert.equal(standing(false, expiresAt - 1), 'pending');
  assert.equal(standing(false, expiresAt), 'expired');
  // A successor started by an answer or by a late one: the predecessor cannot tell which.
  assert.equal(standing(true, expiresAt - 1), 'continued');
  assert.equal(standing(true, expiresAt + 1), 'continued');
  assert.equal(requestStanding(nodes, suspension, true, 0).other, nodes.other);
  assert.equal(requestStanding(nodes, undefined, true, 0), nodes);
  assert.equal(
    requestStanding({ approval: { state: 'skipped' } }, suspension, false, 0).approval.request,
    undefined
  );
});

test('a run that ended suspended shows its held-back node and open groups as suspended', () => {
  const doc = document(
    sequence('run', { kind: 'loop', name: 'rounds', body: sequence('body', step('a'), step('b')) })
  );
  const history = events({ kind: 'run_started' }, start(ref('a')), complete(ref('a')), {
    kind: 'suspended',
    suspension: { reason: 'command', node: 'b', createdAt: 1000 },
  });
  const controls: ControlRecord[] = [
    { cursor: 'v2:1', node: 'rounds', mapIndices: [], visitId: 'rounds', state: 'entered' },
    { cursor: 'v2:3', node: 'b', mapIndices: [], visitId: 'b', state: 'queued' },
  ];
  const before = projectHistory(doc, history, 2, controls);
  assert.equal(before.nodes.rounds.state, 'running');
  assert.equal(before.nodes.b.state, 'queued');
  const ended = projectHistory(doc, history, history.length - 1, controls);
  assert.equal(ended.nodes.rounds.state, 'suspended');
  assert.equal(ended.nodes.b.state, 'suspended');
  assert.doesNotMatch(ended.nodes.b.detail ?? '', /queued/);
  assert.equal(ended.nodes.a.state, 'succeeded');
});

test('suspension keeps the group fallback when structural history is unavailable', () => {
  const doc = document(sequence('run', step('a')));
  const history = events({ kind: 'run_started' }, start(ref('a')), {
    kind: 'suspended',
    suspension: { reason: 'command', node: 'a', createdAt: 1000 },
  });
  assert.equal(projectHistory(doc, history, 1).nodes.run.state, 'running');
  const held = projectHistory(doc, history, 2);
  assert.equal(held.nodes.run.state, 'suspended');
  assert.equal(held.nodes.a.state, 'suspended');
  assert.equal(held.invocations[0].state, 'suspended');
  assert.equal(held.invocations[0].end, undefined, 'holding work is not a recorded settlement');
});
