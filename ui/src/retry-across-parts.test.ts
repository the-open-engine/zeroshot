import test from 'node:test';
import assert from 'node:assert/strict';
import { act, createElement } from 'react';
import { createApiClient } from './api';
import { createRunHistorySource } from './run-history-source';
import type { HistoryEvent, HistoryPage, RunDetail } from './run-history';
import { runDetailFixture } from './test-support';
import { flushEffects, installBrowser, stubWorker, viewerModule } from './run-history-test-support';

const first = '0199f33f-3b44-7d21-9000-000000000031';
const second = '0199f33f-3b44-7d21-9000-000000000033';
const ranges = [first, second].map((partId) => ({
  partId,
  afterCursor: 'v2:0',
  throughCursor: 'v2:4',
}));

/** One part's page as a host sends it: what the part took over travels apart from its events. */
function page(part: string, raw: HistoryEvent['event'][], imported = 0): HistoryPage {
  const records = raw.map((event, index) => ({
    partId: part,
    cursor: `v2:${index + 1}`,
    runCursor: `${part}@v2:${index + 1}`,
    event,
  }));
  const current = part === second;
  return {
    runId: first,
    partId: part,
    currentPartId: second,
    historyRevision: 1,
    ledgerRanges: ranges,
    partAfterCursor: 'v2:0',
    partNextCursor: `v2:${raw.length}`,
    partHeadCursor: `v2:${raw.length}`,
    nextCursor: current ? `${second}@v2:4` : `${second}@v2:0`,
    headCursor: `${second}@v2:4`,
    complete: current,
    finished: false,
    observation: { state: current ? 'active' : 'collecting' },
    events: records.slice(imported),
    ...(imported ? { imports: records.slice(0, imported) } : {}),
  } as HistoryPage;
}

const attempt = (part: string, execution: string) => ({
  runId: part,
  node: 'implement',
  execution,
  nodeInstance: '1',
});
const crash = { status: 'error', code: 'crash' } as const;

test('Steps shows a step that crashed and was retried after the run continued as one step', async (t) => {
  // The first part is suspended right after the crash; the second takes the crashed attempt
  // over and runs the retry.
  const crashed = page(first, [
    { kind: 'run_started' },
    { kind: 'node_started', reference: attempt(first, '1') },
    { kind: 'node_completed', completion: { reference: attempt(first, '1'), outcome: crash } },
    { kind: 'suspended', suspension: { reason: 'command', node: 'implement', createdAt: 1 } },
  ] as HistoryEvent['event'][]);
  const retried = page(
    second,
    [
      {
        kind: 'prior_execution',
        execution: {
          execution: '1',
          node_instance: '1',
          occurrence: { node: 'implement', mapIndices: [] },
          attempt: 1,
          state: { Settled: { outcome: crash } },
        },
      },
      { kind: 'run_started' },
      {
        kind: 'vector',
        vector: { kind: 'continuation', id: 'c1', runId: second, resumedFrom: first },
      },
      { kind: 'node_started', reference: attempt(second, '2'), attempt: 2 },
    ] as unknown as HistoryEvent['event'][],
    1
  );
  const base = runDetailFixture(first);
  const detail: RunDetail = {
    ...base,
    graph: {
      ...base.graph,
      root: { name: 'run', kind: 'seq', children: [{ name: 'implement', kind: 'step' }] },
    },
    partId: second,
    currentPartId: second,
    parts: [first, second],
    phase: 'running',
    historyRevision: 1,
    ledgerRanges: ranges,
    cursor: `${second}@v2:4`,
    terminal: null,
    history: {
      ...base.history,
      initialCursor: `${first}@v2:0`,
      cursor: `${second}@v2:4`,
      complete: false,
    },
  };
  const baseUrl = new URL('http://localhost/ui/api/');
  const fetcher: typeof fetch = async (url) => {
    const { pathname, searchParams } = new URL(String(url));
    const part = searchParams.get('partId');
    if (!pathname.endsWith('/history'))
      return Response.json(part ? { ...detail, partId: part, partView: true } : detail);
    return Response.json(searchParams.get('after') === `${second}@v2:0` ? retried : crashed);
  };
  const source = createRunHistorySource(createApiClient(baseUrl, fetcher), baseUrl, fetcher);
  source.watch = undefined;
  stubWorker(t);
  installBrowser(t);
  // A wide window: the chosen step's record opens beside the list.
  class WideObserver {
    constructor(private readonly callback: (entries: unknown[]) => void) {}
    observe() {
      this.callback([{ contentRect: { width: 1400 } }]);
    }
    unobserve() {}
    disconnect() {}
  }
  Object.defineProperty(globalThis, 'ResizeObserver', { configurable: true, value: WideObserver });
  const { RunHistoryView } = await viewerModule(t);
  const { createRoot } = await import('react-dom/client');
  const container = document.createElement('div');
  document.body.append(container);
  const mount = createRoot(container);
  const texts = (selector: string) =>
    [...container.querySelectorAll(selector)].map((element) => element.textContent);
  try {
    await act(async () =>
      mount.render(createElement(RunHistoryView, { runId: first, source, workers: [] }))
    );
    await flushEffects();
    assert.deepEqual(texts('[data-invocation] .story-meta'), ['2 attempts', 'In progress']);
    assert.match(texts('.run-outcome')[0] ?? '', /1 step · 1 retried/);
    await act(async () =>
      container.querySelector<HTMLElement>('[data-invocation] .story-step-head')!.click()
    );
    await flushEffects();
    assert.deepEqual(texts('.step-attempt option'), ['1 · Crash', '2 · Running']);
  } finally {
    await act(async () => mount.unmount());
    container.remove();
  }
});
