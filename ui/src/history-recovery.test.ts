import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { act, createElement } from 'react';
import { createRoot } from 'react-dom/client';
import type { HistoryEvent, HistoryPage, RunDetail, RunSummary } from './run-history';
import type { RunHistoryReader } from './run-history-source';
import type { HistoryObserver } from './history-stream';
import { historyRetryDelay } from './history-response';
import type { WorkspaceServices } from './workspace-services';
import type { Bootstrap } from './api';
import { ApiError } from './api';
import { createViteTestServer, runDetailFixture } from './test-support';
import {
  clickButton,
  flushEffects,
  installBrowser,
  renderedText,
  showGraph,
  stubWorker,
  viewerModule,
} from './run-history-test-support';

const root = '0199f33f-3b44-7d21-9000-000000000031';
const queued = '0199f33f-3b44-7d21-9000-000000000033';
const reference = (node: string, execution: string) => ({
  runId: root,
  node,
  execution,
  nodeInstance: execution,
});
const events: HistoryEvent['event'][] = ['work', 'later'].flatMap((node, index) => [
  { kind: 'node_started', reference: reference(node, String(index + 1)) },
  { kind: 'safe_log', execution: String(index + 1), line: `${node} original transcript` },
  {
    kind: 'node_completed',
    completion: {
      reference: reference(node, String(index + 1)),
      outcome: { status: index ? 'error' : 'succeeded' },
    },
  },
]);
const terminal: HistoryEvent['event'] = {
  kind: 'terminal',
  result: { status: 'failed', reason: 'unhandled' },
};

/** Advance only the four-second history/list polls, leaving browser and Vite timers alone. */
function pollingTimers(t: TestContext) {
  const pending = new Map<ReturnType<typeof setTimeout>, () => void>();
  const schedule = globalThis.setTimeout;
  const cancel = globalThis.clearTimeout;
  t.mock.method(
    globalThis,
    'setTimeout',
    (callback: (...args: unknown[]) => void, delay?: number, ...args: unknown[]) => {
      if (delay !== 4000) return schedule(callback, delay, ...args);
      const token = {} as ReturnType<typeof setTimeout>;
      pending.set(token, () => callback(...args));
      return token;
    }
  );
  t.mock.method(globalThis, 'clearTimeout', (token?: ReturnType<typeof setTimeout>) => {
    if (!token || !pending.delete(token)) cancel(token);
  });
  return async () => {
    assert.ok(pending.size, 'the selected logical run must still be observed');
    const callbacks = [...pending.values()];
    pending.clear();
    await act(async () => callbacks.forEach((callback) => callback()));
    await flushEffects();
  };
}

function recoveryFixture(observation: 'complete' | 'collecting' = 'complete') {
  const state = { rewound: false, settled: true };
  const detailSignals: (AbortSignal | undefined)[] = [];
  const watchers: { observer: HistoryObserver; signal?: AbortSignal }[] = [];
  const definition = runDetailFixture(root);
  definition.graph.root = {
    name: 'run',
    kind: 'seq',
    children: ['work', 'later'].map((name) => ({ name, kind: 'step' })),
  };
  const ranges = () => [
    { partId: root, afterCursor: 'v2:0', throughCursor: `v2:${state.rewound ? 3 : 7}` },
  ];
  function page(part: string, after: number, values: HistoryEvent['event'][]): HistoryPage {
    const current = state.rewound ? queued : root;
    const head = state.rewound ? 0 : state.settled ? 7 : 6;
    return {
      runId: root,
      partId: part,
      currentPartId: current,
      historyRevision: state.rewound ? 2 : 1,
      ledgerRanges: ranges(),
      partAfterCursor: `v2:${after}`,
      partNextCursor: `v2:${after + values.length}`,
      partHeadCursor: `v2:${part === current ? head : after + values.length}`,
      nextCursor: part === current ? `${part}@v2:${after + values.length}` : `${current}@v2:0`,
      headCursor: `${current}@v2:${head}`,
      complete: part === current && after + values.length === head,
      finished: !state.rewound && state.settled,
      observation: { state: !state.rewound && state.settled ? observation : 'collecting' },
      events: values.map((event, index) => ({
        partId: part,
        cursor: `v2:${after + index + 1}`,
        runCursor: `${part}@v2:${after + index + 1}`,
        event,
      })),
    };
  }
  const source: RunHistoryReader = {
    detail: async (_id, signal) => {
      detailSignals.push(signal);
      const head = state.rewound ? queued : root;
      const cursor = `${head}@v2:${state.rewound ? 0 : state.settled ? 7 : 6}`;
      return {
        ...definition,
        phase: state.rewound ? 'queued' : state.settled ? 'finished' : 'running',
        terminal: !state.rewound && state.settled ? terminal.result : null,
        partId: head,
        currentPartId: head,
        parts: state.rewound ? [root, queued] : [root],
        cursor,
        historyRevision: state.rewound ? 2 : 1,
        ledgerRanges: ranges(),
        observation: { state: !state.rewound && state.settled ? observation : 'collecting' },
        history: {
          ...definition.history,
          initialCursor: `${root}@v2:0`,
          cursor,
          complete: !state.rewound && state.settled,
        },
      };
    },
    page: async (_id, after) => {
      if (!state.rewound) return page(root, 0, state.settled ? [...events, terminal] : events);
      if (after === `${queued}@v2:0`) return page(queued, 0, []);
      assert.ok(
        after === undefined || after === `${root}@v2:0`,
        'rewind must discard the old cursor'
      );
      return page(root, 0, events.slice(0, 3));
    },
    watch: (_id, _after, observer, signal) => {
      watchers.push({ observer, signal });
      return () => {};
    },
  };
  return { state, source, page, detailSignals, watchers, ranges };
}

for (const streamFailed of [false, true]) {
  test(`revision polling retries without ${streamFailed ? 'clearing a stream error' : 'interrupting live history'}`, async (t) => {
    stubWorker(t);
    installBrowser(t);
    const advancePoll = pollingTimers(t);
    const { RunHistoryView } = await viewerModule(t);
    const fixture = recoveryFixture();
    fixture.state.settled = false;
    fixture.source.retryDelay = historyRetryDelay;
    const detail = fixture.source.detail;
    let unavailable = false;
    fixture.source.detail = async (id, signal) => {
      if (unavailable)
        throw new ApiError(503, 'temporary_unavailable', 'Temporary revision read failure');
      return detail(id, signal);
    };
    const container = document.createElement('div');
    document.body.append(container);
    const mount = createRoot(container);
    try {
      await act(async () =>
        mount.render(
          createElement(RunHistoryView, { runId: root, source: fixture.source, workers: [] })
        )
      );
      await flushEffects();
      assert.equal(fixture.watchers.length, 1);
      const live = fixture.watchers[0];
      if (streamFailed) {
        await act(async () => live.observer.error(new Error('History stream failed')));
        await flushEffects();
      }
      unavailable = true;
      await advancePoll();
      unavailable = false;
      await advancePoll();
      assert.doesNotMatch(renderedText(container), /Temporary revision read failure/);
      assert.equal(fixture.watchers.length, 1);
      if (streamFailed) {
        assert.match(renderedText(container), /History stream failed/);
        assert.equal(live.signal?.aborted, true);
      } else {
        assert.equal(live.signal?.aborted, false);
        const page = fixture.page(root, 6, [
          { kind: 'node_started', reference: reference('work', '3') },
        ]);
        page.headCursor = `${root}@v2:7`;
        page.partHeadCursor = 'v2:7';
        page.complete = true;
        await act(async () => live.observer.page(page));
        await flushEffects();
        assert.equal(container.querySelectorAll('[data-invocation]').length, 3);
      }
    } finally {
      await act(async () => mount.unmount());
      container.remove();
    }
  });
}

for (const observation of ['complete', 'collecting', 'pending'] as const) {
  test(`an open viewer observes a rewind after terminal history (${observation})`, async (t) => {
    stubWorker(t);
    installBrowser(t);
    const advancePoll = pollingTimers(t);
    const { RunHistoryView } = await viewerModule(t);
    const fixture = recoveryFixture(observation === 'pending' ? 'complete' : observation);
    if (observation === 'pending') {
      const detail = fixture.source.detail;
      fixture.source.detail = async (id, signal) => {
        if (fixture.state.rewound) throw new ApiError(503, 'history_pending', 'Preparing history');
        return detail(id, signal);
      };
      fixture.source.retryDelay = (cause) =>
        cause instanceof ApiError && cause.code === 'history_pending' ? 1 : undefined;
      fixture.source.forDefinition = (part) => ({
        ...fixture.source,
        detail: async (id, signal) => ({
          ...(await detail(id, signal)),
          partId: part,
          partView: true,
        }),
      });
    }
    fixture.state.settled = false;
    const container = document.createElement('div');
    document.body.append(container);
    const mount = createRoot(container);
    try {
      await act(async () =>
        mount.render(
          createElement(RunHistoryView, { runId: root, source: fixture.source, workers: [] })
        )
      );
      await flushEffects();
      const live = fixture.watchers[0];
      assert.ok(live);
      fixture.state.settled = true;
      await act(async () => live.observer.page(fixture.page(root, 6, [terminal])));
      await flushEffects();
      fixture.state.rewound = true;
      if (observation === 'collecting') await act(async () => live.observer.revision!(2));
      else await advancePoll();
      await flushEffects();
      assert.equal(container.querySelectorAll('[data-invocation]').length, 1);
      assert.doesNotMatch(renderedText(container), /Before the run/);
      assert.doesNotMatch(renderedText(container), new RegExp(`${root}|${queued}`));
    } finally {
      await act(async () => mount.unmount());
      container.remove();
    }
    assert.ok(fixture.detailSignals.every((signal) => signal?.aborted));
  });
}

for (const [firstPart, delayedDefinition] of [
  [queued, false],
  [root, false],
  [root, true],
] as const) {
  test(`C0 restart clears discarded history with an empty ${firstPart === queued ? 'queued' : 'prior'} range${delayedDefinition ? ' and a delayed retained definition' : ''}`, async (t) => {
    stubWorker(t);
    installBrowser(t);
    const advancePoll = pollingTimers(t);
    const { RunHistoryView } = await viewerModule(t);
    const fixture = recoveryFixture();
    const detail = fixture.source.detail;
    const page = fixture.source.page;
    let openDefinition!: (value: RunDetail) => void;
    const pendingDefinition = new Promise<RunDetail>((resolve) => (openDefinition = resolve));
    let openRetained!: () => void;
    const pendingRetained = new Promise<void>((resolve) => (openRetained = resolve));
    let headRead!: () => void;
    const loadedHead = new Promise<void>((resolve) => (headRead = resolve));
    let pendingReads = 0;
    let revisionPages = 0;
    fixture.source.detail = async (id, signal) => {
      if (!fixture.state.rewound) return detail(id, signal);
      if (++pendingReads === 1)
        throw new ApiError(503, 'history_pending', 'Preparing restarted history');
      return pendingDefinition;
    };
    fixture.source.retryDelay = (cause) =>
      cause instanceof ApiError && cause.code === 'history_pending' ? 1 : undefined;
    fixture.source.forDefinition = (part) => ({
      ...fixture.source,
      detail: async (id, signal) => {
        if (delayedDefinition) await pendingRetained;
        return { ...(await detail(id, signal)), partId: part, partView: true };
      },
    });
    fixture.source.page = async (id, after, signal) => {
      if (!fixture.state.rewound) return page(id, after, signal);
      revisionPages++;
      if (after === `${queued}@v2:0`) headRead();
      return {
        ...fixture.page(after === `${queued}@v2:0` ? queued : firstPart, 0, []),
        ledgerRanges: [{ partId: firstPart, afterCursor: 'v2:0', throughCursor: 'v2:0' }],
      };
    };
    const key = 'empty-restart-view';
    const saved = () => JSON.parse(window.sessionStorage.getItem(key)!);
    const container = document.createElement('div');
    document.body.append(container);
    const mount = createRoot(container);
    try {
      await act(async () =>
        mount.render(
          createElement(RunHistoryView, {
            runId: root,
            source: fixture.source,
            workers: [],
            viewKey: key,
          })
        )
      );
      await flushEffects();
      assert.equal(container.querySelectorAll('[data-invocation]').length, 2);
      const later = container.querySelectorAll<HTMLButtonElement>(
        '[data-invocation] .story-step-head'
      )[1];
      await act(async () => later.click());
      await showGraph(container);
      await clickButton(container, 'Show details');
      assert.equal(saved().selected, 'later');
      assert.ok(saved().execution);
      assert.ok(
        container.querySelector('[aria-label="Later"]')?.classList.contains('state-failed')
      );
      const url = window.location.href;

      fixture.state.rewound = true;
      await advancePoll();
      assert.ok(revisionPages, 'the new revision page was read');
      assert.equal(container.querySelectorAll('[data-invocation]').length, 0);
      assert.equal(container.querySelector('[aria-label="Run inspector"]') === null, true);
      assert.equal(container.querySelector('.state-failed') === null, true);
      assert.doesNotMatch(renderedText(container), /original transcript/);
      assert.equal(window.location.href, url);

      const restarted = await detail(root);
      await act(async () => {
        openDefinition({
          ...restarted,
          ledgerRanges: [{ partId: firstPart, afterCursor: 'v2:0', throughCursor: 'v2:0' }],
          history: { ...restarted.history, initialCursor: `${firstPart}@v2:0` },
        });
        await loadedHead;
      });
      await flushEffects();
      assert.ok(container.querySelector('[aria-label="Later"]')?.classList.contains('state-idle'));
      assert.equal(saved().historyRevision, 2);
      assert.notEqual(saved().selected, 'later');
      assert.equal(saved().execution, '');
      assert.equal(saved().cursor, 'v2:0');
      assert.equal(window.location.href, url);
      assert.doesNotMatch(renderedText(container), new RegExp(`${root}|${queued}|@v2:`));
    } finally {
      await act(async () => mount.unmount());
      openDefinition(await detail(root));
      openRetained();
      container.remove();
    }
  });
}

for (const announceHead of [false, true]) {
  test(`inventory rewind initializes playback ${announceHead ? 'with' : 'without'} a new head`, async (t) => {
    stubWorker(t);
    installBrowser(t);
    pollingTimers(t);
    const { RunHistoryView } = await viewerModule(t);
    const fixture = recoveryFixture();
    const props = () => ({
      runId: root,
      source: fixture.source,
      workers: [],
      listedHistoryRevision: fixture.state.rewound ? 2 : 1,
      listedPartId: announceHead ? (fixture.state.rewound ? queued : root) : undefined,
    });
    const container = document.createElement('div');
    document.body.append(container);
    const mount = createRoot(container);
    try {
      await act(async () => mount.render(createElement(RunHistoryView, props())));
      await flushEffects();
      assert.equal(container.querySelectorAll('[data-invocation]').length, 2);
      fixture.state.rewound = true;
      await act(async () => mount.render(createElement(RunHistoryView, props())));
      await flushEffects();
      assert.equal(container.querySelectorAll('[data-invocation]').length, 1);
      assert.doesNotMatch(renderedText(container), /Before the run/);
      assert.equal(fixture.detailSignals.length, 2, 'one reset must own playback initialization');
    } finally {
      await act(async () => mount.unmount());
      container.remove();
    }
  });
}

for (const inFirstPage of [false, true]) {
  test(`standalone rewind keeps the selected run current ${inFirstPage ? 'in' : 'outside'} the inventory page`, async (t) => {
    stubWorker(t);
    installBrowser(t);
    const advancePoll = pollingTimers(t);
    const server = await createViteTestServer(t);
    const { StandaloneRuns } = await server.ssrLoadModule('/src/StandaloneRuns.tsx');
    window.location.hash = `#runs/local/${root}`;
    const fixture = recoveryFixture();
    let lists = 0;
    const source = {
      ...fixture.source,
      list: async () => {
        lists++;
        const runs: RunSummary[] = Array.from({ length: 50 }, (_, index) => ({
          runId: `0199f33f-3b44-7d21-9000-${(0x1000 - index).toString(16).padStart(12, '0')}`,
          title: 'Newer run',
          phase: 'finished',
          cursor: 'v2:0',
          historyAvailable: true,
        }));
        if (inFirstPage)
          runs.push({
            runId: root,
            title: 'Selected run',
            phase: fixture.state.rewound ? 'queued' : 'finished',
            cursor: `${fixture.state.rewound ? queued : root}@v2:0`,
            historyAvailable: true,
            currentPartId: fixture.state.rewound ? queued : root,
            historyRevision: fixture.state.rewound ? 2 : 1,
            ledgerRanges: fixture.ranges(),
          });
        return { runs, nextCursor: runs.at(-1)!.runId };
      },
    };
    const container = document.createElement('div');
    document.body.append(container);
    const mount = createRoot(container);
    try {
      await act(async () =>
        mount.render(
          createElement(StandaloneRuns, {
            services: {
              mount: new URL('https://example.test/'),
              history: source,
            } as WorkspaceServices,
            bootstrap: {
              workspace: { kind: 'platform', id: 'review' },
              workers: [],
            } as unknown as Bootstrap,
            viewScope: 'test',
          })
        )
      );
      await flushEffects();
      assert.equal(container.querySelectorAll('[data-invocation]').length, 2);
      const url = window.location.hash;
      fixture.state.rewound = true;
      if (inFirstPage) await clickButton(container, 'Refresh runs');
      else await advancePoll();
      await flushEffects();
      assert.ok(lists >= 2, 'the first inventory page was refreshed');
      assert.equal(container.querySelectorAll('[data-invocation]').length, 1);
      assert.doesNotMatch(renderedText(container), /Before the run/);
      assert.equal(window.location.hash, url);
    } finally {
      await act(async () => mount.unmount());
      container.remove();
    }
  });
}
