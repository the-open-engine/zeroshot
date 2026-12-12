import { position, v5Detail, v5Page } from './v5-test-support';
import test from 'node:test';
import { createHash } from 'node:crypto';
import assert from 'node:assert/strict';
import { act, createElement } from 'react';
import { createApiClient } from './api';
import { createRunHistorySource } from './run-history-source';
import type { HistoryEvent, HistoryPage, RunDetail } from './run-history';
import { flushEffects, installBrowser, stubWorker, viewerModule } from './run-history-test-support';

const first = '0199f33f-3b44-7d21-9000-000000000031';
const second = '0199f33f-3b44-7d21-9000-000000000033';
function page(part: string, raw: HistoryEvent['event'][]): HistoryPage {
  const current = part === second;
  const start = current ? position(4, first) : position(0, first);
  const records = raw.map((event, index) => ({
    cursor: position(index + 1, part),
    definitionPosition: position(0, part),
    event,
  }));
  return {
    ...v5Page(first, records, start),
    definitionPosition: position(0, part),
    headDefinitionPosition: position(0, second),
    complete: current,
    finished: false,
    nextCursor: records.at(-1)!.cursor,
    headCursor: position(4, second),
    observation: { state: 'active' },
  };
}

const attempt = (part: string, execution: string) => ({
  runId: first,
  node: 'implement',
  execution:
    'nv2-' +
    createHash('sha256')
      .update(part + execution)
      .digest('hex'),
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
  const retried = page(second, [
    {
      kind: 'execution_restored',
      reference: attempt(first, '1'),
      active: false,
      outcome: crash,
    },
    { kind: 'run_started' },
    {
      kind: 'vector',
      vector: { kind: 'continuation', id: 'c1', runId: first },
    },
    { kind: 'node_started', reference: attempt(second, '2'), attempt: 2 },
  ] as unknown as HistoryEvent['event'][]);
  const base = v5Detail(first);
  const detail: RunDetail = {
    ...base,
    graph: {
      ...base.graph,
      root: { name: 'run', kind: 'seq', children: [{ name: 'implement', kind: 'step' }] },
    },
    definitionPosition: position(0, second),
    phase: 'running',
    cursor: retried.headCursor,
    history: { ...base.history, initialCursor: position(0, first), cursor: retried.headCursor },
  };
  const baseUrl = new URL('http://localhost/ui/api/');
  const fetcher: typeof fetch = async (url) => {
    const { pathname, searchParams } = new URL(String(url));
    assert.equal(searchParams.has('partId'), false);
    if (!pathname.endsWith('/history')) {
      const at = searchParams.get('at');
      return Response.json(at ? { ...detail, definitionPosition: at } : detail);
    }
    return Response.json(searchParams.get('after') === crashed.nextCursor ? retried : crashed);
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
