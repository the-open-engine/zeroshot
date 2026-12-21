import test from 'node:test';
import assert from 'node:assert/strict';
import { pathTo, type Document, type GraphNode } from './domain';
import { requestStatus } from './PersonRequestView';
import {
  executionDecision,
  projectHistory,
  type HistoryEvent,
  type Outcome,
  type Reference,
} from './run-history';
import {
  formatDuration,
  frameSections,
  projectOutcome,
  projectStory,
  type StoryEntry,
  type StoryStep,
} from './run-story';

const step = (name: string): GraphNode => ({ name, kind: 'step' });
const seq = (name: string, ...children: GraphNode[]): GraphNode => ({
  name,
  kind: 'seq',
  children,
});
const par = (name: string, ...branches: GraphNode[]): GraphNode => ({
  name,
  kind: 'par',
  branches,
  join: { kind: 'all' },
});
const loop = (name: string, ...children: GraphNode[]): GraphNode => ({
  name,
  kind: 'loop',
  body: seq(`${name}_body`, ...children),
});
const map = (name: string, body: GraphNode): GraphNode => ({ name, kind: 'map', body });
function document(root: GraphNode): Document {
  return {
    name: 'story-run',
    graph: { profile: 'full-v1', initialInput: { kind: 'null' }, policy: {}, root },
    runtime: { harness: 'codex', provider: 'openai', size: 'small', nodes: {} },
  };
}
let executions = 0;
const ref = (node: string, execution = String(++executions), nodeInstance = execution) =>
  ({ node, execution, nodeInstance, runId: 'story-run' }) satisfies Reference;
const start = (reference: Reference, attempt = 1, mapIndices: number[] = []) =>
  ({
    kind: 'node_started',
    reference,
    occurrence: { node: reference.node, mapIndices },
    attempt,
  }) satisfies HistoryEvent['event'];
const complete = (reference: Reference, outcome: Outcome = { status: 'verified' }) =>
  ({ kind: 'node_completed', completion: { reference, outcome } }) satisfies HistoryEvent['event'];
const signal = (reference: Reference, key: string, value: string) =>
  complete(reference, { status: 'verifier', signals: { [key]: value } });
const say = (reference: Reference, line: string) =>
  ({
    kind: 'safe_log',
    execution: reference.execution,
    stream: 'output',
    line,
  }) satisfies HistoryEvent['event'];

function priorReference(event: HistoryEvent['event']): Reference | undefined {
  if (event.kind !== 'prior_execution') return undefined;
  const { execution } = event as unknown as {
    execution: { execution: string; node_instance: string; occurrence: { node: string } };
  };
  return {
    node: execution.occurrence.node,
    execution: execution.execution,
    nodeInstance: execution.node_instance,
  };
}

function story(
  doc: Document,
  values: HistoryEvent['event'][],
  open = true,
  rounds: [Reference, number[]][] = []
) {
  const history = values.map((event, index) => ({ cursor: `v2:${index + 1}`, event }));
  const control = history.flatMap(({ cursor, event }) => {
    const path = rounds.find(
      ([reference]) =>
        reference.execution ===
        (event.kind === 'node_started'
          ? event.reference?.execution
          : priorReference(event)?.execution)
    );
    return path
      ? [
          {
            cursor,
            node: path[0].node,
            mapIndices: event.occurrence?.mapIndices ?? [],
            visitId: `opaque-${path[0].execution}`,
            loopIterations: path[1],
            state: 'completed' as const,
          },
        ]
      : [];
  });
  const { invocations, terminal, handoffs, allControls } = projectHistory(
    doc,
    history,
    history.length - 1,
    control
  );
  return {
    entries: projectStory(doc, invocations, handoffs, undefined, allControls),
    outcome: projectOutcome(doc, invocations, terminal, open, {}, undefined, allControls),
  };
}
/** "!" marks what the list shows in rust or with an attempt count: a failed or retried step. */
const flagged = (steps: StoryStep[]) =>
  steps.some((step) => step.state === 'failed' || step.attempts.length > 1);
const read = (entries: StoryEntry[]) =>
  entries.map((entry) =>
    entry.kind === 'round'
      ? `— Round ${entry.round} · ${entry.loop}`
      : entry.kind === 'continued'
        ? `↪ continued from ${entry.from}`
        : `${flagged(entry.steps) ? '!' : ' '} ${entry.steps
            .map((step) => [step.label, step.decision].filter(Boolean).join(': '))
            .join(' | ')}`
  );

test('a delivery repair reads as one chronological story with rounds, judging no signal value', () => {
  const doc = document(
    seq(
      'run',
      step('worker'),
      loop(
        'change_loop',
        par('reviews', step('acceptance'), step('code')),
        step('deliver'),
        step('delivery_repair')
      )
    )
  );
  const worker = ref('worker'),
    [acceptance1, code1, deliver1, repair] = [
      'acceptance',
      'code',
      'deliver',
      'delivery_repair',
    ].map((node) => ref(node)),
    [acceptance2, code2, deliver2] = ['acceptance', 'code', 'deliver'].map((node) => ref(node));
  const { entries, outcome } = story(
    doc,
    [
      start(worker),
      say(worker, 'Added the missing tenant boundary check.'),
      complete(worker),
      start(acceptance1),
      start(code1),
      signal(code1, 'verdict', 'accepted'),
      signal(acceptance1, 'verdict', 'accepted'),
      start(deliver1),
      say(deliver1, 'The formatting check rejected the new fixture.'),
      signal(deliver1, 'delivery', 'ci_failed'),
      start(repair),
      complete(repair),
      start(acceptance2),
      start(code2),
      signal(acceptance2, 'verdict', 'accepted'),
      signal(code2, 'verdict', 'accepted'),
      start(deliver2),
      signal(deliver2, 'delivery', 'merged'),
      { kind: 'terminal', result: { status: 'succeeded', output: null } },
    ],
    true,
    [
      [acceptance1, [1]],
      [code1, [1]],
      [deliver1, [1]],
      [repair, [1]],
      [acceptance2, [2]],
      [code2, [2]],
      [deliver2, [2]],
    ]
  );
  assert.deepEqual(read(entries), [
    '  Worker',
    '— Round 1 · Change loop',
    '  Acceptance: Accepted | Code: Accepted',
    '  Deliver: Ci failed',
    '  Delivery repair',
    '— Round 2 · Change loop',
    '  Acceptance: Accepted | Code: Accepted',
    '  Deliver: Merged',
  ]);
  const reviews = entries[2];
  assert.equal(reviews.kind === 'work' && reviews.group, 'In parallel · Reviews');
  assert.equal(entries[0].kind === 'work' && entries[0].group, undefined);
  const deliver = entries[3];
  assert.equal(
    deliver.kind === 'work' && deliver.steps[0].line,
    'The formatting check rejected the new fixture.'
  );
  assert.deepEqual(outcome, {
    text: 'Run completed',
    state: 'succeeded',
    facts: ['8 steps', '2 rounds of change loop'],
  });
});

test('map items that run together share an entry, and a failed item flags it', () => {
  const doc = document(seq('run', map('suites', step('investigate')), step('report')));
  const items = [0, 1, 2].map((index) => ref('investigate', `i${index}`, `i${index}`));
  const report = ref('report');
  const { entries, outcome } = story(doc, [
    ...items.map((reference, index) => start(reference, 1, [index])),
    complete(items[0]),
    complete(items[1], { status: 'error', code: 'timeout' }),
    complete(items[2]),
    start(report),
  ]);
  assert.deepEqual(read(entries), [
    '! Investigate | Investigate: Timeout | Investigate',
    '  Report',
  ]);
  const [suites] = entries;
  assert.equal(suites.kind === 'work' && suites.group, '3 items · Suites');
  assert.deepEqual(suites.kind === 'work' && suites.steps.map((step) => step.item), [
    'Item 1',
    'Item 2',
    'Item 3',
  ]);
  assert.equal(outcome.text, 'Running Report');
});

test('a retry folds into its execution instead of appearing twice', () => {
  const doc = document(seq('run', step('build')));
  const first = ref('build', 'b1', 'b'),
    second = ref('build', 'b2', 'b');
  const { entries, outcome } = story(doc, [
    start(first),
    complete(first, { status: 'error', code: 'provider_timeout' }),
    start(second, 2),
    complete(second),
  ]);
  assert.deepEqual(read(entries), ['! Build']);
  assert.deepEqual(
    entries[0].kind === 'work' && entries[0].steps[0].attempts.map((attempt) => attempt.id),
    ['b1', 'b2']
  );
  assert.equal(entries[0].kind === 'work' && entries[0].steps[0].invocation, 'b1');
  assert.deepEqual(outcome.facts, ['1 step', '1 retried']);
});

test('the outcome names the round of running work, and token totals over partial usage are bounds', () => {
  const doc = document(seq('run', step('plan'), loop('rounds', step('fix'))));
  doc.runtime.nodes = { plan: { kind: 'agent' }, fix: { kind: 'agent' } };
  const plan = ref('plan'),
    fix = ref('fix');
  const { outcome } = story(
    doc,
    [
      start(plan),
      {
        kind: 'token_usage_observed',
        execution: plan.execution,
        usage: { inputTokens: 1_000, outputTokens: 500 },
      },
      complete(plan),
      start(fix),
    ],
    true,
    [[fix, [1]]]
  );
  assert.deepEqual(outcome, {
    text: 'Running Fix (round 1)',
    state: 'running',
    facts: ['2 steps', '1 round of rounds', '≥ 1.5K tokens'],
  });
});

test('between steps, the outcome says whether more history can still arrive', () => {
  const doc = document(seq('run', step('plan'), step('build')));
  const plan = ref('plan');
  const events: HistoryEvent['event'][] = [start(plan), complete(plan)];
  assert.equal(story(doc, events, true).outcome.text, 'Waiting for the next step');
  assert.equal(story(doc, events, false).outcome.text, 'No further history recorded');
  assert.deepEqual(story(doc, []).outcome, {
    text: 'Waiting for the next step',
    state: 'idle',
    facts: [],
  });
});

test('a question to a person reads as waiting, then as answered after a handoff to a new run', () => {
  const ask: GraphNode = { name: 'approval', kind: 'verifier', worker: 'builtin.request.ask@1' };
  const doc = document(seq('run', step('implement'), ask, step('ship')));
  const implement = ref('implement'),
    approval = ref('approval');
  const question = {
    id: 'q1',
    text: 'Approve these changes?',
    signals: { decision: ['approved', 'rejected'] },
    output: { kind: 'record', fields: {} },
    expiresAt: 9_000_000,
  };
  const paused = story(doc, [
    start(implement),
    complete(implement),
    start(approval),
    { kind: 'request_deferred', reference: approval },
    {
      kind: 'suspended',
      suspension: { reason: 'request', node: 'approval', createdAt: 1_000, request: question },
    },
  ]);
  assert.deepEqual(read(paused.entries), ['  Implement', '  Approval: Waiting for an answer']);
  const [, asking] = paused.entries;
  assert.equal(asking.kind === 'work' && asking.steps[0].request?.text, 'Approve these changes?');
  assert.deepEqual(paused.outcome, {
    text: 'Waiting for a person · Approve these changes?',
    state: 'suspended',
    facts: ['2 steps'],
  });

  const ship = ref('ship');
  const continued = story(doc, [
    {
      kind: 'prior_execution',
      execution: {
        execution: implement.execution,
        node_instance: implement.nodeInstance,
        occurrence: { node: 'implement', mapIndices: [] },
        state: { Settled: { outcome: { status: 'verified' } } },
      },
    } as unknown as HistoryEvent['event'],
    {
      kind: 'prior_execution',
      execution: {
        execution: approval.execution,
        node_instance: approval.nodeInstance,
        occurrence: { node: 'approval', mapIndices: [] },
        state: 'Active',
      },
    } as unknown as HistoryEvent['event'],
    {
      kind: 'vector',
      vector: { kind: 'request', node: 'approval', createdAt: 1_000, ...question },
    },
    { kind: 'vector', vector: { kind: 'continuation', id: 'c1', resumedFrom: 'first-run' } },
    {
      kind: 'vector',
      vector: {
        kind: 'answer',
        id: 'a1',
        createdAt: 4_000,
        requestId: 'q1',
        answer: { signals: { decision: 'approved' }, output: {} },
      },
    },
    complete(
      { ...approval, runId: 'second-run' },
      {
        status: 'verifier',
        signals: { decision: 'approved' },
      }
    ),
    start(ship),
  ]);
  assert.deepEqual(read(continued.entries), [
    '  Implement',
    '  Approval: Approved',
    '↪ continued from first-run',
    '  Ship',
  ]);
  assert.equal(continued.outcome.text, 'Running Ship');
});

test('a request that expired reads as unanswered and is flagged', () => {
  const ask: GraphNode = { name: 'approval', kind: 'verifier', worker: 'builtin.request.ask@1' };
  const doc = document(seq('run', ask));
  const approval = ref('approval');
  // The run that asked paused; its continuation carries the held request in and records
  // the expiry, then settles the request as timed out.
  const { entries } = story(doc, [
    {
      kind: 'prior_execution',
      execution: {
        execution: approval.execution,
        node_instance: approval.nodeInstance,
        occurrence: { node: 'approval', mapIndices: [] },
        attempt: 1,
        input: { text: 'Approve?' },
        state: 'Active',
      },
    } as unknown as HistoryEvent['event'],
    {
      kind: 'vector',
      vector: {
        kind: 'request',
        id: 'q1',
        node: 'approval',
        text: 'Approve?',
        signals: { decision: ['approved'] },
        output: null,
        expiresAt: 5,
      },
    },
    { kind: 'vector', vector: { kind: 'expiry', id: 'e1', requestId: 'q1', createdAt: 6 } },
    complete(approval, { status: 'error', code: 'timeout' }),
  ]);
  assert.deepEqual(read(entries), ['! Approval: No answer in time']);
});

test('a step that first runs in a later round is filed under that round, not under its own count', () => {
  const doc = document(seq('run', loop('rounds', step('review'), step('deliver'))));
  const [review1, review2, deliver] = ['review', 'review', 'deliver'].map((node) => ref(node));
  const { entries } = story(
    doc,
    [
      start(review1),
      signal(review1, 'verdict', 'rejected'),
      start(review2),
      signal(review2, 'verdict', 'accepted'),
      start(deliver),
      complete(deliver),
    ],
    true,
    [
      [review1, [1]],
      [review2, [2]],
      [deliver, [2]],
    ]
  );
  assert.deepEqual(read(entries), [
    '— Round 1 · Rounds',
    '  Review: Rejected',
    '— Round 2 · Rounds',
    '  Review: Accepted',
    '  Deliver',
  ]);
});

test('durations come from recorded times; running steps count to the position, carried-over ones stay unknown', () => {
  const doc = document(seq('run', step('plan'), step('build'), step('ship')));
  const [plan, buildA, buildB, ship] = [
    ref('plan'),
    ref('build', 'b1', 'b'),
    ref('build', 'b2', 'b'),
    ref('ship'),
  ];
  const timed = (event: HistoryEvent['event'], recordedAt: number) => ({ event, recordedAt });
  const history = [
    timed(
      {
        kind: 'prior_execution',
        execution: {
          execution: plan.execution,
          node_instance: plan.nodeInstance,
          occurrence: { node: 'plan', mapIndices: [] },
          state: { Settled: { outcome: { status: 'verified' } } },
        },
      } as unknown as HistoryEvent['event'],
      1_000
    ),
    timed(start(buildA), 2_000),
    timed(complete(buildA, { status: 'error', code: 'provider_timeout' }), 5_000),
    timed(start(buildB, 2), 6_000),
    timed(complete(buildB), 74_000),
    timed(start(ship), 80_000),
    timed(
      { kind: 'safe_log', execution: ship.execution, stream: 'output', line: 'Pushing' },
      95_000
    ),
  ].map((entry, index) => ({ cursor: `v2:${index + 1}`, ...entry }));
  const { invocations, handoffs, clock, terminal } = projectHistory(
    doc,
    history,
    history.length - 1
  );
  const steps = projectStory(doc, invocations, handoffs, clock.at).flatMap((entry) =>
    entry.kind === 'work' ? entry.steps : []
  );
  assert.deepEqual(
    steps.map((item) => [
      item.label,
      item.durationMs === undefined ? '—' : formatDuration(item.durationMs),
    ]),
    [
      ['Plan', '—'],
      ['Build', '1m 12s'],
      ['Ship', '15s'],
    ]
  );
  const outcome = projectOutcome(doc, invocations, terminal, true, clock);
  assert.ok(outcome.facts.includes('1m 34s so far'), outcome.facts.join(' | '));
});

test('a step that uses no model never makes the token total a lower bound', () => {
  const doc = document(seq('run', step('write'), step('deliver')));
  doc.runtime.nodes = { write: { kind: 'agent' }, deliver: { kind: 'git_delivery' } };
  const write = ref('write'),
    deliver = ref('deliver');
  const { outcome } = story(doc, [
    start(write),
    {
      kind: 'token_usage_observed',
      execution: write.execution,
      usage: { inputTokens: 2_000, outputTokens: 500 },
    },
    complete(write),
    start(deliver),
    complete(deliver),
  ]);
  assert.ok(outcome.facts.includes('2.5K tokens'), outcome.facts.join(' | '));
});

test('one map pass stays one group when its lanes stagger the items', () => {
  const doc = document(seq('run', map('suites', step('investigate'))));
  const items = [0, 1, 2].map((index) => ref('investigate', `l${index}`, `l${index}`));
  const { entries } = story(doc, [
    start(items[0], 1, [0]),
    start(items[1], 1, [1]),
    complete(items[0]),
    start(items[2], 1, [2]),
    complete(items[1]),
    complete(items[2]),
  ]);
  assert.equal(entries.length, 1);
  const [suites] = entries;
  assert.equal(suites.kind === 'work' && suites.group, '3 items · Suites');
  assert.equal(suites.kind === 'work' && suites.steps.length, 3);
});

/** A run that asked a question in a loop round, continued by the run its answer started. */
function continuedRound(doc: Document, usage?: Record<string, number>) {
  const implement = ref('implement'),
    approval = ref('approval'),
    ship = ref('ship');
  const prior = (reference: Reference, state: unknown) =>
    ({
      kind: 'prior_execution',
      execution: {
        execution: reference.execution,
        node_instance: reference.nodeInstance,
        occurrence: { node: reference.node, mapIndices: [] },
        state,
      },
    }) as unknown as HistoryEvent['event'];
  const events: HistoryEvent['event'][] = [
    prior(implement, { Settled: { outcome: { status: 'verified' } } }),
    prior(approval, 'Active'),
    {
      kind: 'vector',
      vector: {
        kind: 'request',
        id: 'q1',
        node: 'approval',
        createdAt: 1_000,
        text: 'Approve?',
        signals: { decision: ['approved', 'rejected'] },
        output: null,
        expiresAt: 9_000_000,
      },
    },
    { kind: 'vector', vector: { kind: 'continuation', id: 'c1', resumedFrom: 'first-run' } },
    {
      kind: 'vector',
      vector: {
        kind: 'answer',
        id: 'a1',
        createdAt: 4_000,
        requestId: 'q1',
        answer: { signals: { decision: 'approved' }, output: {} },
      },
    },
    complete(
      { ...approval, runId: 'second-run' },
      { status: 'verifier', signals: { decision: 'approved' } }
    ),
    start(ship),
  ];
  if (usage) events.push({ kind: 'token_usage_observed', execution: ship.execution, usage });
  return story(
    doc,
    events,
    true,
    events.flatMap((event) => {
      const reference = event.reference ?? priorReference(event);
      return reference &&
        pathTo(doc.graph.root, reference.node).some((node) => node.kind === 'loop')
        ? [[reference, [1]] as [Reference, number[]]]
        : [];
    })
  );
}

test('work after a handoff in the middle of a round repeats the round heading', () => {
  const ask: GraphNode = { name: 'approval', kind: 'verifier', worker: 'builtin.request.ask@1' };
  const doc = document(seq('run', loop('rounds', step('implement'), ask, step('ship'))));
  const { entries } = continuedRound(doc);
  assert.deepEqual(read(entries), [
    '— Round 1 · Rounds',
    '  Implement',
    '  Approval: Approved',
    '↪ continued from first-run',
    '— Round 1 · Rounds',
    '  Ship',
  ]);
  assert.equal(new Set(entries.map((entry) => entry.id)).size, entries.length);
});

test('carried-over work never makes a successor run’s token total a lower bound', () => {
  const ask: GraphNode = { name: 'approval', kind: 'verifier', worker: 'builtin.request.ask@1' };
  const doc = document(seq('run', step('implement'), ask, step('ship')));
  doc.runtime.nodes = { implement: { kind: 'agent' }, ship: { kind: 'agent' } };
  const { outcome } = continuedRound(doc, { inputTokens: 1_000, outputTokens: 500 });
  assert.ok(outcome.facts.includes('1.5K tokens'), outcome.facts.join(' | '));
});

test('a suspended request that has an answer reads as answered, not waiting', () => {
  const request = {
    id: 'q1',
    node: 'approval',
    text: 'Approve?',
    signals: { decision: ['approved', 'rejected'] },
    output: null,
    expiresAt: 9_000,
  };
  const invocation = {
    id: '1',
    node: 'approval',
    instance: '1',
    attempt: 1,
    mapIndices: [],
    visit: 1,
    start: 0,
    input: null,
    state: 'suspended' as const,
    logs: [],
  };
  assert.equal(executionDecision({ ...invocation, request }), 'Waiting for an answer');
  assert.equal(
    executionDecision({
      ...invocation,
      request: {
        ...request,
        resolution: { kind: 'answer', signals: { decision: 'approved' }, output: {} },
      },
    }),
    'Approved'
  );
  assert.equal(
    executionDecision({
      ...invocation,
      request: { ...request, resolution: { kind: 'answer', signals: {}, output: {} } },
    }),
    'Answered'
  );
});

test('a run whose early events predate recorded times has no start time or duration', () => {
  const doc = document(seq('run', step('plan'), step('build')));
  const plan = ref('plan'),
    build = ref('build');
  const history: HistoryEvent[] = [
    { cursor: 'v2:1', event: start(plan) },
    { cursor: 'v2:2', event: complete(plan) },
    { cursor: 'v2:3', event: start(build), recordedAt: 50_000 },
    { cursor: 'v2:4', event: complete(build), recordedAt: 80_000 },
  ];
  const { invocations, terminal, clock } = projectHistory(doc, history, history.length - 1);
  assert.deepEqual(clock, { at: 80_000 });
  const outcome = projectOutcome(doc, invocations, terminal, false, clock);
  assert.deepEqual(outcome.facts, ['2 steps']);
  const timed = history.map((entry, index) => ({ ...entry, recordedAt: 1_000 * (index + 1) }));
  assert.deepEqual(projectHistory(doc, timed, timed.length - 1).clock, {
    first: 1_000,
    at: 4_000,
  });
});

test('a question handed to a successor reads as handed off, never as still waiting', () => {
  const ask: GraphNode = { name: 'approval', kind: 'verifier', worker: 'builtin.request.ask@1' };
  const doc = document(seq('run', ask));
  const approval = ref('approval');
  const request = {
    id: 'q1',
    text: 'Approve?',
    signals: { decision: ['approved'] },
    output: null,
    expiresAt: Date.UTC(2020, 0, 2),
  };
  const history = [
    start(approval),
    { kind: 'request_deferred', reference: approval },
    {
      kind: 'suspended',
      suspension: { reason: 'request', node: 'approval', createdAt: Date.UTC(2020, 0, 1), request },
    },
  ].map((event, index) => ({ cursor: `v2:${index + 1}`, event }) as HistoryEvent);
  const { invocations, terminal } = projectHistory(doc, history, history.length - 1);
  const asked = invocations[0].request!;
  assert.equal(
    projectOutcome(doc, invocations, terminal, false, {}, 'next-run').text,
    'Continuing'
  );
  assert.equal(
    projectOutcome(doc, invocations, terminal, true, {}, undefined, [], {
      pendingHandoff: 'Queued',
    }).text,
    'Queued'
  );
  assert.equal(requestStatus(asked, { waiting: false, pendingHandoff: 'Queued' }), 'Handed off');
  // Its duration is final: the run stopped here and continued elsewhere.
  assert.deepEqual(
    projectOutcome(doc, invocations, terminal, false, { first: 1_000, at: 61_000 }, 'next-run')
      .facts,
    ['1 step', '1m 00s']
  );
  assert.ok(
    projectOutcome(
      doc,
      invocations,
      terminal,
      true,
      { first: 1_000, at: 61_000 },
      'next-run'
    ).facts.includes('1m 00s so far')
  );
  // While replaying, the run still waited at that position.
  assert.equal(
    projectOutcome(doc, invocations, terminal, true, {}, 'next-run').text,
    'Waiting for a person · Approve?'
  );
  const now = Date.UTC(2026, 5, 1);
  assert.equal(requestStatus(asked, { waiting: false, successor: 'next-run' }, now), 'Continuing');
  assert.match(requestStatus(asked, { waiting: false }, now), /closed without an answer$/);
  // A deadline in another year names its year, so it cannot be misread.
  const waiting = requestStatus(asked, { waiting: true }, now);
  assert.match(waiting, /^Deadline passed .*2020.* · no answer recorded in this run$/);
});

test('a recorded timer suspension has a final duration, including without held active siblings', () => {
  const doc = document(seq('run', step('cooldown')));
  const cooldown = ref('cooldown');
  const suspension = {
    reason: 'wait' as const,
    node: 'cooldown',
    createdAt: 4000,
    wait: { dueAt: 60000 },
  };
  const events: HistoryEvent[] = [
    { cursor: 'v2:1', recordedAt: 1000, event: start(cooldown) },
    { cursor: 'v2:2', recordedAt: 3000, event: { kind: 'wait_deferred', reference: cooldown } },
    { cursor: 'v2:3', recordedAt: 4000, event: { kind: 'suspended', suspension } },
  ];
  for (const history of [events, events.map(({ recordedAt, ...event }) => event)]) {
    const before = projectHistory(doc, history, 1);
    assert.equal(before.suspension, undefined);
    const projection = projectHistory(doc, history, 2);
    const { invocations, terminal, clock, controls } = projection;
    const outcome = projectOutcome(
      doc,
      invocations,
      terminal,
      false,
      clock,
      undefined,
      controls,
      projection
    );
    assert.equal(outcome.state, 'suspended');
    assert.match(outcome.text, /Suspended \(wait\) at cooldown until 1970-01-01T00:01:00.000Z/);
    assert.deepEqual(outcome.facts, history === events ? ['1 step', '3s'] : ['1 step']);
    assert.doesNotMatch(outcome.text, /No further history/);
  }
});

test('a map heading counts its items, not the steps each item ran', () => {
  const doc = document(seq('run', map('suites', seq('suite', step('build'), step('check')))));
  const [build0, build1, check0, check1] = ['build', 'build', 'check', 'check'].map((node) =>
    ref(node)
  );
  const { entries } = story(doc, [
    start(build0, 1, [0]),
    start(build1, 1, [1]),
    complete(build0),
    complete(build1),
    start(check0, 1, [0]),
    start(check1, 1, [1]),
  ]);
  const groups = entries.flatMap((entry) => (entry.kind === 'work' ? [entry.group] : []));
  assert.deepEqual(groups, ['2 items · Suites']);
});

/** Projects a story with structural visits, as the reducer records them per loop round. */
function storyWithRounds(
  doc: Document,
  values: {
    event: HistoryEvent['event'];
    rounds?: [node: string, mapIndices: number[], number[]];
  }[]
) {
  const history = values.map(({ event }, index) => ({ cursor: `v2:${index + 1}`, event }));
  const control = values.flatMap(({ rounds }, index) =>
    rounds
      ? [
          {
            cursor: `v2:${index + 1}`,
            node: rounds[0],
            mapIndices: rounds[1],
            visitId: `opaque-${index}`,
            loopIterations: rounds[2],
            state: 'entered' as const,
          },
        ]
      : []
  );
  const { invocations, controls } = projectHistory(doc, history, history.length - 1, control);
  return projectStory(doc, invocations, [], undefined, controls);
}

test('each map item counts its own loop rounds', () => {
  const doc = document(seq('run', map('suites', loop('rounds', step('fix'), step('check')))));
  const [fix0, fix0again, fix1] = ['fix', 'fix', 'fix'].map((node) => ref(node));
  const entries = storyWithRounds(doc, [
    { event: start(fix0, 1, [0]), rounds: ['rounds_body', [0], [1]] },
    { event: complete(fix0) },
    { event: start(fix0again, 1, [0]), rounds: ['rounds_body', [0], [2]] },
    { event: complete(fix0again) },
    { event: start(fix1, 1, [1]), rounds: ['rounds_body', [1], [1]] },
  ]);
  assert.deepEqual(
    entries.flatMap((entry) => (entry.kind === 'round' ? [entry.round] : [])),
    [1, 2, 1]
  );
});

test('an inner loop counts its rounds afresh in each outer round', () => {
  const doc = document(seq('run', loop('outer', loop('inner', step('draft'), step('review')))));
  const drafts = [1, 2, 3].map(() => ref('draft'));
  const entries = storyWithRounds(doc, [
    { event: start(drafts[0]), rounds: ['inner_body', [], [1, 1]] },
    { event: complete(drafts[0]) },
    { event: start(drafts[1]), rounds: ['inner_body', [], [1, 2]] },
    { event: complete(drafts[1]) },
    { event: start(drafts[2]), rounds: ['inner_body', [], [2, 1]] },
  ]);
  assert.deepEqual(read(entries), [
    '— Round 1 · Inner',
    '  Draft',
    '— Round 2 · Inner',
    '  Draft',
    '— Round 1 · Inner',
    '  Draft',
  ]);
});

test('a live group keeps its key as members join, so open rows stay mounted', () => {
  const doc = document(seq('run', map('suites', step('investigate'))));
  const items = [0, 1].map((index) => ref('investigate', `k${index}`, `k${index}`));
  const first = story(doc, [start(items[0], 1, [0])]).entries;
  const both = story(doc, [start(items[0], 1, [0]), start(items[1], 1, [1])]).entries;
  assert.equal(both.length, 1);
  assert.equal(first[0].id, both[0].id);
});

test('a decision step without reported usage leaves the token total a lower bound', () => {
  const doc = document(seq('run', step('write'), step('judge')));
  doc.runtime.nodes = { write: { kind: 'agent' }, judge: { kind: 'decision' } };
  const write = ref('write'),
    judge = ref('judge');
  const { outcome } = story(doc, [
    start(write),
    {
      kind: 'token_usage_observed',
      execution: write.execution,
      usage: { inputTokens: 2_000, outputTokens: 500 },
    },
    complete(write),
    start(judge),
    complete(judge),
  ]);
  assert.ok(outcome.facts.includes('≥ 2.5K tokens'), outcome.facts.join(' | '));
});

test('one recorded parallel pass stays together when a member skipped earlier rounds', () => {
  const doc = document(seq('run', loop('rounds', par('checks', step('lint'), step('fuzz')))));
  const [lint1, lint2, fuzz] = ['lint', 'lint', 'fuzz'].map((node) => ref(node));
  const entries = storyWithRounds(doc, [
    { event: start(lint1), rounds: ['checks', [], [1]] },
    { event: complete(lint1) },
    { event: start(lint2), rounds: ['checks', [], [2]] },
    { event: start(fuzz), rounds: ['fuzz', [], [2]] },
  ]);
  assert.deepEqual(read(entries), [
    '— Round 1 · Rounds',
    '  Lint',
    '— Round 2 · Rounds',
    '  Lint | Fuzz',
  ]);
});

test('a loop that ran out of rounds says so beside its count, whatever it was repeating for', () => {
  const until = {
    kind: 'in',
    value: { name: 'probe', source: 'signal', field: 'state' },
    labels: ['ready'],
  };
  const doc = document(
    seq('run', map('hosts', { ...loop('poll', step('probe')), until }), loop('twice', step('tidy')))
  );
  const [busy, stillBusy, ready] = ['probe', 'probe', 'probe'].map((node) => ref(node));
  const [tidy, tidyAgain] = ['tidy', 'tidy'].map((node) => ref(node));
  const history = [
    start(busy, 1, [0]),
    signal(busy, 'state', 'busy'),
    start(stillBusy, 1, [0]),
    signal(stillBusy, 'state', 'busy'),
    start(ready, 1, [1]),
    signal(ready, 'state', 'ready'),
    start(tidy),
    complete(tidy),
    start(tidyAgain),
    complete(tidyAgain),
  ].map((event, index) => ({ cursor: `v2:${index + 1}`, event }));
  const { invocations, terminal } = projectHistory(doc, history, history.length - 1);
  const ended = (node: string, mapIndices: number[], detail: string) => ({
    cursor: 'v2:10',
    node,
    mapIndices,
    visitId: JSON.stringify([node, mapIndices]),
    state: 'completed' as const,
    detail,
    start: 0,
    updated: 0,
    visit: 1,
  });
  const paths = invocations.map((invocation, index) => ({
    ...ended(invocation.node, invocation.mapIndices, ''),
    visitId: `opaque-${index}`,
    start: invocation.start,
    updated: invocation.start,
    loopIterations: [[1], [2], [1], [1], [2]][index],
  }));
  const facts = (controls: ReturnType<typeof ended>[]) =>
    projectOutcome(doc, invocations, terminal, false, {}, undefined, [...controls, ...paths]).facts;
  // One host never became ready; the loop that repeats a set number of times just ran them all.
  assert.deepEqual(
    facts([
      ended('poll', [0], 'exhausted'),
      ended('poll', [1], 'converged'),
      ended('twice', [], 'exhausted'),
    ]),
    ['5 steps', '2 rounds of poll, limit reached 1 of 2 times', '2 rounds of twice']
  );
  assert.deepEqual(facts([ended('poll', [0], 'exhausted')]).slice(1, 2), [
    '2 rounds of poll, limit reached',
  ]);
  assert.deepEqual(facts([ended('poll', [0], 'converged')]).slice(1, 2), ['2 rounds of poll']);
  // A part that continues the run reports the loops that ended before it again, as the same visit.
  const again = { ...ended('poll', [0], 'exhausted'), partId: 'next', visit: 2 };
  assert.deepEqual(facts([ended('poll', [0], 'exhausted'), again]).slice(1, 2), [
    '2 rounds of poll, limit reached',
  ]);
});

test('a round names an item only when the loop itself ran for that item', () => {
  const rounds = (entries: StoryEntry[]) =>
    entries.flatMap((entry) =>
      entry.kind === 'round' ? [`${entry.round}${entry.item ? ` · ${entry.item}` : ''}`] : []
    );
  // Each item repeats on its own: the round is that item's.
  const perItem = document(seq('run', map('suites', loop('rounds', step('fix'), step('check')))));
  const [fix0, fix1] = ['fix', 'fix'].map((node) => ref(node));
  assert.deepEqual(
    rounds(
      story(
        perItem,
        [start(fix0, 1, [0]), complete(fix0), start(fix1, 1, [1]), complete(fix1)],
        true,
        [
          [fix0, [1]],
          [fix1, [1]],
        ]
      ).entries
    ),
    ['1 · Item 1', '1 · Item 2']
  );
  // One round covers every item: it is nobody's in particular.
  const perRound = document(seq('run', loop('passes', map('files', step('tidy'))), step('sum')));
  const [tidy0, tidy1, sum] = ['tidy', 'tidy', 'sum'].map((node) => ref(node));
  const { entries } = story(
    perRound,
    [
      start(tidy0, 1, [0]),
      start(tidy1, 1, [1]),
      complete(tidy0),
      complete(tidy1),
      start(sum),
      complete(sum),
    ],
    true,
    [
      [tidy0, [1]],
      [tidy1, [1]],
    ]
  );
  assert.deepEqual(rounds(entries), ['1']);
  // The step after the loop ran in no round.
  const last = entries.at(-1)!;
  assert.ok(last.kind === 'work' && last.round === undefined && last.steps[0].node === 'sum');
});

test('a round a handoff interrupted goes on in its own row; a new round starts the next part', () => {
  const round = (id: string, number: number, place?: string, item?: string) =>
    ({ kind: 'round', id, round: number, loop: 'Rounds', place, item }) as const;
  const work = (id: string): StoryEntry => ({
    kind: 'work',
    id,
    state: 'succeeded',
    round: 'Rounds',
    steps: [],
  });
  const handoff = (id: string) => ({ kind: 'continued', id, from: 'first' }) as const;
  const rows = (entries: StoryEntry[]) =>
    frameSections(entries)
      .filter((section) => section.round)
      .map((section) => [section.round!.round, section.work.map((entry) => entry.id).join(' ')]);
  assert.deepEqual(
    rows([
      round('a', 1, 'rounds#1'),
      work('implement'),
      handoff('answered'),
      round('b', 1, 'rounds#1'),
      work('ship'),
      round('c', 2, 'rounds#2'),
      work('implement again'),
    ]),
    [
      [1, 'implement ship'],
      [2, 'implement again'],
    ]
  );
  // Items of a map take turns; each item's round goes on in its own row after the handoff, also
  // when the handoff is followed at once by another.
  assert.deepEqual(
    rows([
      round('a', 1, 'one#1', 'one'),
      work('implement one'),
      round('b', 1, 'two#1', 'two'),
      work('implement two'),
      handoff('answered'),
      handoff('answered again'),
      round('c', 1, 'two#1', 'two'),
      work('ship two'),
      round('d', 1, 'one#1', 'one'),
      work('ship one'),
    ]),
    [
      [1, 'implement one ship one'],
      [1, 'implement two ship two'],
    ]
  );
  // A round known only from a step's own visits, which count afresh in each part, is not joined.
  assert.deepEqual(
    rows([round('a', 1), work('implement'), handoff('answered'), round('b', 1), work('ship')]),
    [
      [1, 'implement'],
      [1, 'ship'],
    ]
  );
});

/** One part of a continued run, as a host sends it: every event names its part and its time. */
const inPart = (partId: string, from: number, ...events: HistoryEvent['event'][]) =>
  events.map((event, index) => ({
    partId,
    cursor: `${partId}@v2:${index + 1}`,
    recordedAt: from + 1_000 * index,
    event,
  }));
/** A settled execution of the earlier part, carried into the part that continues the run. */
const carried = (reference: Reference, attempt: number, outcome: Outcome) =>
  ({
    kind: 'prior_execution',
    execution: {
      execution: reference.execution,
      node_instance: reference.nodeInstance,
      occurrence: { node: reference.node, mapIndices: [] },
      attempt,
      input: null,
      state: { Settled: { outcome } },
    },
  }) as unknown as HistoryEvent['event'];
const continued = (from: string): HistoryEvent['event'] => ({
  kind: 'vector',
  vector: { kind: 'continuation', id: `after-${from}`, resumedFrom: from },
});
const crash: Outcome = { status: 'error', code: 'crash' };
const partStory = (doc: Document, history: ReturnType<typeof inPart>) => {
  const { invocations, terminal, handoffs, clock } = projectHistory(
    doc,
    history,
    history.length - 1
  );
  const steps = projectStory(doc, invocations, handoffs, clock.at).flatMap((entry) =>
    entry.kind === 'work' ? entry.steps : []
  );
  return {
    steps,
    rows: steps.map(
      (step) =>
        `${step.label} ${step.state} ${step.attempts.map((attempt) => attempt.attempt).join(',')}`
    ),
    outcome: projectOutcome(doc, invocations, terminal, false, clock),
  };
};

test('a step retried after the run continued in a new part is one step with all its attempts', () => {
  const doc = document(seq('run', step('build')));
  // The engine keeps a step's node instance for its retries and gives each attempt an execution.
  const [first, second, again] = ['1', '2', '3'].map((execution) => ref('build', execution, '1'));
  const failed = { kind: 'terminal', result: { status: 'failed', reason: 'unhandled' } } as const;
  const done = { kind: 'terminal', result: { status: 'succeeded', output: null } } as const;
  // A resume restores the checkpoint before the last attempt: the part that continues the run
  // carries the first attempt over and makes the second again.
  const resumed = inPart(
    'next',
    3_600_000,
    carried(first, 1, crash),
    continued('first'),
    start(again, 2),
    complete(again),
    done
  );
  // The host has removed what the resume replaced: the first part ends at the restored checkpoint.
  const surviving = partStory(doc, [
    ...inPart('first', 0, start(first), complete(first, crash)),
    ...resumed,
  ]);
  assert.deepEqual(surviving.rows, ['Build succeeded 1,2']);
  assert.equal(surviving.outcome.text, 'Run completed');
  assert.deepEqual(surviving.outcome.facts.slice(0, 2), ['1 step', '1 retried']);
  // One second for the crash and one for the retry; the hour until the resume is no work.
  assert.equal(surviving.steps[0].durationMs, 2_000);
  // A host that keeps the replaced attempt shows it with the others; the step stands as it ended.
  const physical = partStory(doc, [
    ...inPart(
      'first',
      0,
      start(first),
      complete(first, crash),
      start(second, 2),
      complete(second, crash),
      failed
    ),
    ...resumed,
  ]);
  assert.deepEqual(physical.rows, ['Build succeeded 1,2,2']);
  assert.deepEqual(physical.outcome.facts.slice(0, 2), ['1 step', '1 retried']);
});

test('a step the next part runs from its first attempt is a step of its own', () => {
  const doc = document(seq('run', step('build')));
  const [first, anew] = ['1', '1'].map((execution) => ref('build', execution, '1'));
  // Restored before the step's first attempt, nothing of it is carried over: the next part
  // starts it afresh, and only a host that removes replaced work drops the failed one.
  const { rows, outcome } = partStory(doc, [
    ...inPart('first', 0, start(first), complete(first, crash), {
      kind: 'terminal',
      result: { status: 'failed', reason: 'unhandled' },
    }),
    ...inPart('next', 3_600_000, continued('first'), start(anew), complete(anew), {
      kind: 'terminal',
      result: { status: 'succeeded', output: null },
    }),
  ]);
  assert.deepEqual(rows, ['Build failed 1', 'Build succeeded 1']);
  assert.deepEqual(outcome.facts.slice(0, 2), ['2 steps', '1 failed']);
});

/** The rounds of a story with the steps in each, as a reader sees them. */
const roundsOf = (entries: ReturnType<typeof projectStory>) =>
  frameSections(entries)
    .filter((section) => section.round)
    .map((section) => [
      section.round!.round,
      section.work
        .flatMap((entry) => entry.steps)
        .map(
          (step) => `${step.label} ${step.attempts.map((attempt) => attempt.attempt).join(',')}`
        ),
    ]);

test('a retry in old history stays attached without fabricating a loop round', () => {
  const doc = document(seq('run', loop('rounds', step('lint'), step('build'), step('deploy'))));
  const lint = ['1', '3'].map((execution) => ref('lint', execution, 'lint'));
  const [one, two, again] = ['2', '4', '5'].map((execution) => ref('build', execution, 'build'));
  const deploy = ref('deploy', '6', 'deploy');
  const history = [
    ...inPart(
      'first',
      0,
      start(lint[0]),
      complete(lint[0]),
      start(one),
      complete(one),
      start(lint[1]),
      complete(lint[1]),
      start(two),
      complete(two, crash)
    ),
    ...inPart(
      'next',
      3_600_000,
      carried(lint[0], 1, { status: 'verified' }),
      carried(one, 1, { status: 'verified' }),
      carried(lint[1], 1, { status: 'verified' }),
      carried(two, 1, crash),
      continued('first'),
      start(again, 2),
      complete(again),
      start(deploy),
      complete(deploy)
    ),
  ];
  const { invocations, handoffs } = projectHistory(doc, history, history.length - 1);
  const entries = projectStory(doc, invocations, handoffs);
  assert.deepEqual(roundsOf(entries), []);
  const work = entries.flatMap((entry) => (entry.kind === 'work' ? entry.steps : []));
  assert.equal(work.length, 5);
  assert.equal(
    work.find((step) => step.node === 'build' && step.attempts.length === 2)?.attempts.length,
    2
  );
});

test('a part read on its own keeps a retried step with the group it ran in', () => {
  const doc = document(
    seq('run', loop('rounds', par('checks', step('build'), step('test')), step('deploy')))
  );
  const build = ['1', '4'].map((execution) => ref('build', execution, execution));
  const again = ref('build', '6', '4');
  const tests = ['2', '5'].map((execution) => ref('test', execution, execution));
  const deploy = ['3', '7'].map((execution) => ref('deploy', execution, execution));
  // Only the part that continued the run is on view. What it took over is there as copies, in
  // the order the engine writes them: after the continuation, before the part's own work and
  // before its own record of the round and the group.
  const history = inPart(
    'next',
    0,
    continued('first'),
    carried(build[0], 1, { status: 'verified' }),
    carried(tests[0], 1, { status: 'verified' }),
    carried(deploy[0], 1, { status: 'verified' }),
    carried(build[1], 1, crash),
    carried(tests[1], 1, { status: 'verified' }),
    start(again, 2),
    complete(again),
    start(deploy[1]),
    complete(deploy[1])
  );
  const control = ['rounds_body', 'checks'].map((node) => ({
    partId: 'next',
    cursor: 'next@v2:7',
    node,
    mapIndices: [],
    visitId: `opaque-${node}`,
    loopIterations: [2],
    state: 'entered' as const,
  }));
  const { invocations, handoffs, allControls } = projectHistory(
    doc,
    history,
    history.length - 1,
    control
  );
  const work = projectStory(doc, invocations, handoffs, undefined, allControls).flatMap((entry) =>
    entry.kind === 'work'
      ? [
          entry.steps.map(
            (step) => `${step.label} ${step.attempts.map((attempt) => attempt.attempt).join(',')}`
          ),
        ]
      : []
  );
  // The retried build stays beside the test it ran next to, although only its retry is this
  // part's own work.
  assert.deepEqual(work, [
    ['Build 1', 'Test 1'],
    ['Deploy 1'],
    ['Build 1,2', 'Test 1'],
    ['Deploy 1'],
  ]);
});
