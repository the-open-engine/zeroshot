import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { act, createElement } from 'react';
import type { GraphNode } from './domain';
import {
  historyMoments,
  type HistoryEvent,
  type HistoryPage,
  type Reference,
  type RunDetail,
} from './run-history';
import { appendHistory, readRunDetail, type RunHistoryReader } from './run-history-source';
import { runDetailFixture } from './test-support';
import {
  flushEffects,
  installBrowser,
  renderedText,
  stubWorker,
  viewerModule,
} from './run-history-test-support';

const ROOT = '0199f33f-3b44-7d21-9000-000000000031';
const DISCARDED = '0199f33f-3b44-7d21-9000-000000000032';
const CURRENT = '0199f33f-3b44-7d21-9000-000000000033';

type Range = { partId: string; afterCursor: string; throughCursor: string };

const step = (name: string): GraphNode => ({ name, kind: 'step' });
const ref = (part: string, node: string, execution: string) =>
  ({ node, execution, nodeInstance: execution, runId: part }) satisfies Reference;
const start = (reference: Reference) =>
  ({
    kind: 'node_started',
    reference,
    occurrence: { node: reference.node, mapIndices: [] },
    attempt: 1,
  }) satisfies HistoryEvent['event'];
const complete = (reference: Reference) =>
  ({
    kind: 'node_completed',
    completion: { reference, outcome: { status: 'verified' } },
  }) satisfies HistoryEvent['event'];
const prior = (node: string, execution: string) =>
  ({
    kind: 'prior_execution',
    execution: {
      execution,
      node_instance: execution,
      occurrence: { node, mapIndices: [] },
      attempt: 1,
      state: { Settled: { outcome: { status: 'verified' } } },
    },
  }) as unknown as HistoryEvent['event'];
const continuation = (part: string, from: string, checkpointId?: string) =>
  ({
    kind: 'vector',
    vector: { id: `c-${part}`, kind: 'continuation', runId: part, resumedFrom: from, checkpointId },
  }) satisfies HistoryEvent['event'];

/** One surviving range as the host serves it: a later part's seeds travel apart from its events. */
function rangePage(
  ranges: Range[],
  index: number,
  raw: HistoryEvent['event'][],
  revision: number,
  finished: boolean
): HistoryPage {
  const range = ranges[index];
  const current = ranges.at(-1)!;
  const records = raw.map((event, position) => ({
    partId: range.partId,
    cursor: `v2:${position + 1}`,
    runCursor: `${range.partId}@v2:${position + 1}`,
    event,
  }));
  const next = ranges[index + 1];
  const last = range === current;
  return {
    runId: ranges[0].partId,
    partId: range.partId,
    currentPartId: current.partId,
    historyRevision: revision,
    ledgerRanges: ranges,
    partAfterCursor: 'v2:0',
    partNextCursor: range.throughCursor,
    partHeadCursor: range.throughCursor,
    nextCursor: next
      ? `${next.partId}@${next.afterCursor}`
      : `${range.partId}@${range.throughCursor}`,
    headCursor: `${current.partId}@${current.throughCursor}`,
    complete: last,
    finished: last && finished,
    observation: { state: last && finished ? 'complete' : 'collecting' },
    events: records.filter((record) => index === 0 || record.event.kind !== 'prior_execution'),
    ...(index === 0
      ? {}
      : { imports: records.filter((record) => record.event.kind === 'prior_execution') }),
  } as HistoryPage;
}

/** The first part ran `plan`; the current part goes on with `build`. */
function twoParts(finished: boolean, revision: number, from = ROOT) {
  const first: HistoryEvent['event'][] = [
    { kind: 'run_started' },
    start(ref(ROOT, 'plan', '1')),
    complete(ref(ROOT, 'plan', '1')),
  ];
  const second: HistoryEvent['event'][] = [
    continuation(CURRENT, from, from === ROOT ? undefined : 'checkpoint-after-plan'),
    prior('plan', '1'),
    { kind: 'run_started' },
    start(ref(CURRENT, 'build', '2')),
    ...(finished
      ? ([
          complete(ref(CURRENT, 'build', '2')),
          { kind: 'terminal', result: { status: 'succeeded', output: null } },
        ] satisfies HistoryEvent['event'][])
      : []),
  ];
  const ranges = [
    { partId: ROOT, afterCursor: 'v2:0', throughCursor: `v2:${first.length}` },
    { partId: CURRENT, afterCursor: 'v2:0', throughCursor: `v2:${second.length}` },
  ];
  const pages = [
    rangePage(ranges, 0, first, revision, finished),
    rangePage(ranges, 1, second, revision, finished),
  ];
  const base = runDetailFixture(ROOT);
  const head = `${CURRENT}@v2:${second.length}`;
  const detail = {
    ...base,
    graph: {
      ...base.graph,
      root: { name: 'run', kind: 'seq', children: [step('plan'), step('build')] },
    },
    partId: CURRENT,
    currentPartId: CURRENT,
    parts: [ROOT, CURRENT],
    phase: finished ? 'finished' : 'running',
    terminal: finished ? { status: 'succeeded', output: null } : null,
    historyRevision: revision,
    ledgerRanges: ranges,
    cursor: head,
    observation: { state: finished ? 'complete' : 'collecting' },
    history: { ...base.history, initialCursor: `${ROOT}@v2:0`, cursor: head, complete: finished },
  } as RunDetail;
  const page: RunHistoryReader['page'] = async (_, after) =>
    after === `${CURRENT}@v2:0` ? pages[1] : pages[0];
  return { detail, pages, page, head };
}

async function mountViewer(
  t: TestContext,
  props: { runId: string; source: RunHistoryReader; viewKey?: string }
) {
  stubWorker(t);
  installBrowser(t);
  const { RunHistoryView } = await viewerModule(t);
  const { createRoot } = await import('react-dom/client');
  const container = document.createElement('div');
  document.body.append(container);
  const mount = createRoot(container);
  return {
    container,
    // Without onOpenRun, as an embedding host mounts it: nothing rewrites the requested ID.
    async render() {
      await act(async () =>
        mount.render(createElement(RunHistoryView, { ...props, workers: [], embedded: true }))
      );
      await flushEffects();
    },
    async close() {
      await act(async () => mount.unmount());
      container.remove();
    },
  };
}

// A rewind from the checkpoint after `plan` discarded the part between the two that survive.
for (const [name, id] of [
  ['its own ID', ROOT],
  ['a surviving part', CURRENT],
  ['a part a rewind discarded', DISCARDED],
] as const)
  test(`a running rewound run opened by ${name} is followed live`, async (t) => {
    const { detail, page, head } = twoParts(false, 3, DISCARDED);
    const watched: string[] = [];
    const source: RunHistoryReader = {
      // The HTTP source's own acceptance check: it lets a discarded part's bookmark open the run.
      detail: async (requested) =>
        readRunDetail(
          JSON.parse(JSON.stringify({ ...detail, requestedRunId: requested })),
          requested
        ),
      page,
      watch: (run, after) => {
        watched.push(`${run} after ${after}`);
        return () => {};
      },
    };
    const view = await mountViewer(t, { runId: id, source });
    try {
      await view.render();
      assert.deepEqual(watched, [`${ROOT} after ${head}`]);
    } finally {
      await view.close();
    }
  });

test("a position on a later part's start keeps its own moment", () => {
  const { pages } = twoParts(true, 1);
  const events = appendHistory(
    appendHistory([], pages[0], `${ROOT}@v2:0`),
    pages[1],
    pages[0].nextCursor
  );
  const pinned = events.findIndex(
    (record) => record.partId === CURRENT && record.event.kind === 'run_started'
  );
  assert.ok(pinned > 0);
  assert.ok(historyMoments(events, pinned).some((moment) => moment.index === pinned));
  // Unpinned, the run still has one logical start.
  assert.equal(
    historyMoments(events).filter((moment) => events[moment.index]?.event.kind === 'run_started')
      .length,
    1
  );
});

test("a finished run reopens at a position saved on its second part's start", async (t) => {
  const { detail, page } = twoParts(true, 1);
  const view = await mountViewer(t, {
    runId: ROOT,
    source: { detail: async () => detail, page },
    viewKey: 'saved-at-second-start',
  });
  // What the view saved while it followed the run and the newest record was that start.
  window.sessionStorage.setItem(
    'saved-at-second-start',
    JSON.stringify({
      historyRevision: 1,
      selected: 'run',
      inspector: false,
      execution: '',
      following: true,
      cursor: `${CURRENT}@v2:3`,
      layout: 'story',
    })
  );
  try {
    await view.render();
    assert.doesNotMatch(renderedText(view.container), /No steps recorded at this point/);
    assert.ok(view.container.querySelectorAll('[data-invocation]').length >= 1);
  } finally {
    await view.close();
  }
});
