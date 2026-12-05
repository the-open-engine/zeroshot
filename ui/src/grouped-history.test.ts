import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { act, createElement } from 'react';
import { ApiError, createApiClient } from './api';
import {
  appendHistory,
  createRunHistorySource,
  readRunDetail,
  type RunHistoryReader,
} from './run-history-source';
import { groupedControlPage } from './grouped-history';
import { projectHistory, type HistoryEvent, type HistoryPage, type RunDetail } from './run-history';
import { mergeRunPage, runFilter, runMenuStatus, searchRunMenu } from './run-menu';
import { projectStory } from './run-story';
import { runDetailFixture } from './test-support';
import {
  clickButton,
  flushEffects,
  installBrowser,
  loadMoreHistory,
  renderedText,
  showGraph,
  stubWorker,
  viewerModule,
} from './run-history-test-support';
import type { HistoryObserver } from './history-stream';

const root = '0199f33f-3b44-7d21-9000-000000000031';
const child = '0199f33f-3b44-7d21-9000-000000000032';
const page = (
  part: string,
  current: string,
  after: number,
  events: HistoryEvent['event'][],
  head: number
): HistoryPage => {
  const afterCursor = `v2:${after}`,
    next = `v2:${after + events.length}`;
  return {
    runId: root,
    partId: part,
    currentPartId: current,
    partAfterCursor: afterCursor,
    partNextCursor: next,
    partHeadCursor: part === current ? `v2:${head}` : next,
    nextCursor: part === current ? `${part}@${next}` : `${current}@v2:0`,
    headCursor: `${current}@v2:${head}`,
    complete: part === current && after + events.length === head,
    observation: { state: 'collecting' },
    events: events.map((event, index) => ({
      partId: part,
      cursor: `v2:${after + index + 1}`,
      runCursor: `${part}@v2:${after + index + 1}`,
      event,
    })),
  };
};
const continuation: HistoryEvent['event'] = {
  kind: 'vector',
  vector: {
    id: 'continue',
    kind: 'continuation',
    runId: child,
    resumedFrom: root,
    checkpointId: 'checkpoint-2',
  },
};
const suspended: HistoryEvent['event'] = {
  kind: 'suspended',
  suspension: { reason: 'command', node: 'work', createdAt: 1234 },
};
const terminal: HistoryEvent['event'] = {
  kind: 'terminal',
  result: { status: 'succeeded', output: null },
};
const ref = (part: string, node: string, id: string) => ({
  runId: part,
  node,
  execution: id,
  nodeInstance: id,
});
const doc = runDetailFixture(root);
doc.graph.root = {
  name: 'run',
  kind: 'seq',
  children: [
    { name: 'work', kind: 'step' },
    { name: 'later', kind: 'step' },
  ],
};
const definition = (head: string, phase: string): RunDetail => ({
  ...doc,
  partId: head,
  currentPartId: head,
  parts: head === root ? [root] : [root, child],
  phase,
  cursor: `${head}@v2:2`,
  history: { ...doc.history, initialCursor: `${root}@v2:0`, cursor: `${head}@v2:2` },
});

function importPriorWork(page: HistoryPage) {
  const [seed] = page.events.splice(1, 1);
  Object.assign(seed.event, {
    execution: {
      execution: '1',
      node_instance: '1',
      occurrence: { node: 'work', mapIndices: [] },
      state: { Settled: { outcome: { status: 'succeeded' } } },
    },
  });
  page.imports = [seed];
}

test('rewind seeds rebuild only the selected graph while Steps preserves original attempts and transcripts', () => {
  const first = page(
    root,
    child,
    0,
    [
      { kind: 'node_started', reference: ref(root, 'work', '1') },
      { kind: 'safe_log', execution: '1', line: 'before' },
      {
        kind: 'node_completed',
        completion: { reference: ref(root, 'work', '1'), outcome: { status: 'succeeded' } },
      },
      { kind: 'node_started', reference: ref(root, 'later', '2') },
      {
        kind: 'node_completed',
        completion: { reference: ref(root, 'later', '2'), outcome: { status: 'error' } },
      },
      { kind: 'terminal', result: { status: 'failed', reason: 'unhandled' } },
    ],
    5
  );
  const second = page(
    child,
    child,
    0,
    [
      continuation,
      { kind: 'prior_execution' },
      { kind: 'node_started', reference: ref(child, 'later', '2') },
      { kind: 'safe_log', execution: '2', line: 'retried' },
      terminal,
    ],
    5
  );
  importPriorWork(second);
  second.events[0].resumeReason = 'checkpoint';
  const prior = appendHistory([], first, `${root}@v2:0`);
  const history = appendHistory(prior, second, first.nextCursor);
  const document = { name: root, graph: doc.graph, runtime: doc.runtime };
  const before = projectHistory(document, history, prior.length - 1);
  assert.equal(before.nodes.later.state, 'failed');
  const rewind = projectHistory(document, history, prior.length + 1);
  assert.equal(rewind.nodes.work.state, 'succeeded');
  assert.ok(!rewind.nodes.later || rewind.nodes.later.state === 'idle');
  assert.equal(rewind.terminal, undefined);
  const done = projectHistory(document, history, history.length - 1);
  assert.equal(done.invocations.length, 3);
  assert.equal(new Set(done.invocations.map((work) => work.id)).size, 3);
  assert.equal(done.invocations[0].logs[0].text, 'before');
  assert.equal(done.invocations[2].logs[0].text, 'retried');
  assert.deepEqual(
    projectStory(document, done.invocations, done.handoffs)
      .filter((entry) => entry.kind === 'continued')
      .map((entry) => entry.label),
    ['Restored checkpoint checkpoint-2']
  );
  assert.equal(readRunDetail(definition(child, 'running'), child).runId, root);
  assert.throws(() => appendHistory(prior, second, `${root}@v2:0`), /gap/);
});

test('a copied vector with a reducer transition retains its native replay anchor', () => {
  const part = page(child, child, 0, [continuation], 1);
  part.events = [];
  part.omittedCursors = ['v2:1'];
  part.importedControl = [
    {
      partId: child,
      cursor: 'v2:1',
      runCursor: `${child}@v2:1`,
      visitId: 'visit',
      node: 'run',
      mapIndices: [],
      state: 'entered',
    },
  ];
  const normalized = groupedControlPage(part);
  assert.equal(normalized.events[0].event.kind, 'control_position');
  assert.equal(normalized.control?.[0].cursor, normalized.events[0].cursor);
});

async function renderViewer(
  t: TestContext,
  source: RunHistoryReader,
  runId = root,
  embedded = false,
  viewKey?: string
) {
  stubWorker(t);
  installBrowser(t);
  const { RunHistoryView } = await viewerModule(t);
  const { createRoot } = await import('react-dom/client');
  const container = document.createElement('div');
  document.body.append(container);
  const mount = createRoot(container);
  await act(async () =>
    mount.render(createElement(RunHistoryView, { runId, source, workers: [], embedded, viewKey }))
  );
  await flushEffects();
  return {
    container,
    async close() {
      await act(async () => mount.unmount());
      container.remove();
    },
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

test('loading another bounded batch at the same revision preserves the current Graph view', async (t) => {
  const key = 'same-revision-view';
  const events: HistoryEvent['event'][] = [
    { kind: 'node_started', reference: ref(root, 'work', '1') },
    { kind: 'safe_log', execution: '1', line: 'retained transcript' },
    {
      kind: 'node_completed',
      completion: { reference: ref(root, 'work', '1'), outcome: { status: 'succeeded' } },
    },
    ...Array.from({ length: 6000 }, (): HistoryEvent['event'] => ({
      kind: 'safe_log',
      line: 'extra',
    })),
  ];
  const cursor = `${root}@v2:${events.length}`;
  const ledgerRanges = [
    { partId: root, afterCursor: 'v2:0', throughCursor: `v2:${events.length}` },
  ];
  const reads: (string | undefined)[] = [];
  const source: RunHistoryReader = {
    detail: async () => ({
      ...definition(root, 'finished'),
      historyRevision: 1,
      ledgerRanges,
      cursor,
      history: { ...doc.history, initialCursor: `${root}@v2:0`, cursor, complete: true },
    }),
    page: async (_, after) => {
      reads.push(after);
      const offset = Number(after?.split('v2:')[1] ?? 0);
      return {
        ...page(root, root, offset, events.slice(offset, offset + 250), events.length),
        historyRevision: 1,
        ledgerRanges,
      };
    },
  };
  const { container, close } = await renderViewer(t, source, root, false, key);
  const url = window.location.href;
  const saved = () => JSON.parse(window.sessionStorage.getItem(key)!);
  try {
    assert.equal(reads.length, 20, 'the first batch stops at the replay limit');
    const work = container.querySelector<HTMLButtonElement>('[data-invocation] .story-step-head')!;
    await act(async () => work.click());
    await showGraph(container);
    await clickButton(container, 'Show details');
    const view = saved();
    assert.equal(view.selected, 'work');
    assert.ok(view.execution);
    assert.equal(view.inspector, true);
    await loadMoreHistory(container);
    await flushEffects();
    assert.equal(reads[20], `${root}@v2:5000`, 'pagination continues from the retained cursor');
    assert.equal(reads.length, 25);
    assert.ok(container.querySelector('[aria-label="Run inspector"]'));
    assert.match(renderedText(container), /retained transcript/);
    assert.deepEqual(saved(), view, 'selection, playback, inspector and canvas stay unchanged');
    assert.equal(window.location.href, url);
  } finally {
    await close();
  }
});

test('loading another bounded batch detects a rewind in detail before using its removed cursor', async (t) => {
  const key = 'bounded-rewind-view';
  const oldEvents: HistoryEvent['event'][] = [
    { kind: 'node_started', reference: ref(root, 'work', '1') },
    { kind: 'safe_log', execution: '1', line: 'surviving transcript' },
    {
      kind: 'node_completed',
      completion: { reference: ref(root, 'work', '1'), outcome: { status: 'succeeded' } },
    },
    { kind: 'node_started', reference: ref(root, 'later', '2') },
    { kind: 'safe_log', execution: '2', line: 'discarded transcript' },
    ...Array.from({ length: 6000 }, (): HistoryEvent['event'] => ({
      kind: 'safe_log',
      execution: '2',
      line: 'discarded buffer',
    })),
  ];
  let rewound = false;
  let oldReads = 0;
  let watches = 0;
  const newReads: (string | undefined)[] = [];
  const heldPage = deferred<HistoryPage>();
  const remaining = [{ partId: root, afterCursor: 'v2:0', throughCursor: 'v2:3' }];
  const kept = page(root, child, 0, oldEvents.slice(0, 3), 0);
  Object.assign(kept, { historyRevision: 2, ledgerRanges: remaining });
  const empty = page(child, child, 0, [], 0);
  Object.assign(empty, { historyRevision: 2, ledgerRanges: remaining });
  const source: RunHistoryReader = {
    detail: async () => ({
      ...definition(rewound ? child : root, rewound ? 'pending' : 'finished'),
      historyRevision: rewound ? 2 : 1,
    }),
    async page(_, after) {
      if (rewound) {
        newReads.push(after);
        if (after === `${root}@v2:0`) return heldPage.promise;
        assert.equal(after, `${child}@v2:0`, 'a removed cursor cannot be reused');
        return empty;
      }
      oldReads++;
      const offset = Number(after?.split('v2:')[1] ?? 0);
      return {
        ...page(root, root, offset, oldEvents.slice(offset, offset + 250), oldEvents.length),
        historyRevision: 1,
      };
    },
    watch() {
      watches++;
      return () => {};
    },
  };
  const { container, close } = await renderViewer(t, source, root, false, key);
  const url = window.location.href;
  try {
    assert.equal(oldReads, 20, 'the first batch stops at the replay limit');
    assert.equal(watches, 0);
    const later = container.querySelectorAll<HTMLButtonElement>(
      '[data-invocation] .story-step-head'
    )[1];
    await act(async () => later.click());
    assert.match(renderedText(container), /discarded buffer/);
    const saved = () => JSON.parse(window.sessionStorage.getItem(key)!);
    assert.equal(saved().selected, 'later');
    assert.ok(saved().execution);
    rewound = true;
    await loadMoreHistory(container);
    await flushEffects();
    assert.equal(newReads[0], `${root}@v2:0`, 'detail revision restarts the timeline');
    assert.doesNotMatch(renderedText(container), /discarded transcript|discarded buffer/);
    await act(async () => heldPage.resolve(kept));
    await flushEffects();
    assert.deepEqual(newReads, [`${root}@v2:0`, `${child}@v2:0`]);
    assert.equal(container.querySelectorAll('[data-invocation]').length, 1);
    const first = container.querySelector<HTMLButtonElement>('[data-invocation] .story-step-head')!;
    await act(async () => first.click());
    assert.match(renderedText(container), /surviving transcript/);
    assert.equal(saved().historyRevision, 2);
    assert.notEqual(saved().selected, 'later');
    assert.equal(watches, 1, 'the queued head can attach its live subscription');
    assert.equal(window.location.href, url);
    assert.doesNotMatch(renderedText(container), new RegExp(`${root}|${child}|@v2:`));
    await showGraph(container);
    assert.equal(
      container.querySelector('[aria-label="Later"]')?.classList.contains('state-idle'),
      true
    );
  } finally {
    heldPage.resolve(kept);
    await close();
  }
});

test('cold open replays retained steps while the head is queued and preserves a pinned graph on arrival', async (t) => {
  const pending = () =>
    Response.json(
      { code: 'history_pending', message: 'Preparing the current part' },
      { status: 503 }
    );
  const metadataRequested = deferred<void>();
  const retainedLoaded = deferred<void>();
  const headPage = deferred<HistoryPage>();
  const headDetail = deferred<RunDetail>();
  const first = page(
    root,
    child,
    0,
    [
      { kind: 'node_started', reference: ref(root, 'work', '1') },
      { kind: 'safe_log', execution: '1', line: 'retained compiler output' },
      suspended,
    ],
    0
  );
  const exact = {
    ...definition(child, 'suspended'),
    partId: root,
    partView: true,
    runtime: { ...doc.runtime, harness: 'pi', provider: 'anthropic' },
  };
  let opens = 0;
  const reads: (string | undefined)[] = [];
  const base = new URL('http://localhost/ui/api/');
  const fetcher: typeof fetch = async (url) => {
    const { pathname, searchParams } = new URL(String(url));
    if (pathname.endsWith('/history')) {
      assert.equal(pathname, base.pathname + 'runs/' + child + '/history');
      const after = searchParams.get('after') ?? undefined;
      reads.push(after);
      if (after === undefined) return reads.length === 1 ? pending() : Response.json(first);
      assert.equal(after, `${child}@v2:0`);
      retainedLoaded.resolve();
      return Response.json(await headPage.promise);
    }
    if (searchParams.has('partId')) {
      assert.equal(searchParams.get('partId'), root);
      assert.equal(pathname, base.pathname + 'runs/' + child);
      return Response.json(exact);
    }
    if (pathname === base.pathname + 'runs/' + child) {
      return pending();
    }
    assert.equal(pathname, base.pathname + 'runs/' + root);
    if (++opens === 1) return pending();
    metadataRequested.resolve();
    return Response.json(await headDetail.promise);
  };
  const source = createRunHistorySource(createApiClient(base, fetcher), base, fetcher);
  source.retryDelay = (cause) =>
    cause instanceof ApiError && cause.code === 'history_pending' ? 1 : undefined;
  const { container, close } = await renderViewer(t, source, child);
  try {
    await act(async () => retainedLoaded.promise);
    assert.match(renderedText(container), /retained compiler output/);
    assert.deepEqual(reads, [undefined, undefined, `${child}@v2:0`]);
    await showGraph(container);
    await clickButton(container, 'Previous event');
    await clickButton(container, 'Show details');
    const position = () =>
      container.querySelector<HTMLInputElement>('[aria-label="History position"]')!.value;
    const pinned = position();
    assert.match(renderedText(container), /pi \/ anthropic/);
    await act(async () =>
      headPage.resolve({
        ...page(child, child, 0, [continuation, terminal], 2),
        finished: true,
        observation: { state: 'complete' },
      })
    );
    await metadataRequested.promise;
    await act(async () => headDetail.resolve(definition(child, 'finished')));
    await flushEffects();
    assert.equal(position(), pinned);
    assert.match(renderedText(container), /pi \/ anthropic/);
    await clickButton(container, 'Go to latest');
    assert.match(renderedText(container), /codex \/ openai/);
  } finally {
    await close();
  }
});

for (const [version, retainedPart, lower] of [
  ['v2', root, 2],
  ['v2', child, 0],
  ['v1', root, 2],
  ['v1', child, 0],
] as const) {
  test(
    `queued ${version} retained history with ${retainedPart === root ? 'a nonzero boundary' : 'a different first part'}`,
    { timeout: 5000 },
    async (t) => {
      const queued = '0199f33f-3b44-7d21-9000-000000000033';
      const publicStart = 1_760_722_631_492;
      const privateStart = 1_796_275_375_212;
      const ranges = [
        { partId: retainedPart, afterCursor: `v2:${lower}`, throughCursor: `v2:${lower + 3}` },
      ];
      const retained = page(
        retainedPart,
        queued,
        lower,
        [
          { kind: 'node_started', reference: ref(retainedPart, 'work', '1') },
          { kind: 'safe_log', execution: '1', line: 'canonical surviving transcript' },
          {
            kind: 'node_completed',
            completion: {
              reference: ref(retainedPart, 'work', '1'),
              outcome: { status: 'succeeded' },
            },
          },
        ],
        0
      );
      if (version === 'v2') Object.assign(retained, { historyRevision: 3, ledgerRanges: ranges });
      const exact = {
        ...definition(queued, 'suspended'),
        createdAt: retainedPart === root ? publicStart : privateStart,
        partId: retainedPart,
        partView: true,
        parts: [retainedPart, queued],
      };
      const progress = deferred<'retained' | 'retried'>();
      const metadataRequested = deferred<void>();
      const heldDetail = deferred<RunDetail>();
      const heldPage = deferred<HistoryPage>();
      const exactReads: string[] = [];
      let detailReads = 0;
      const base = new URL('http://localhost/ui/api/');
      const fetcher: typeof fetch = async (url) => {
        const { pathname, searchParams } = new URL(String(url));
        assert.equal(pathname.replace(/\/history$/, ''), base.pathname + 'runs/' + root);
        if (pathname.endsWith('/history')) {
          const after = searchParams.get('after');
          if (after === null) return Response.json(retained);
          assert.equal(after, `${queued}@v2:0`);
          progress.resolve('retained');
          return Response.json(await heldPage.promise);
        }
        if (searchParams.has('partId')) {
          exactReads.push(searchParams.get('partId')!);
          return Response.json(exact);
        }
        if (++detailReads === 1) return Response.json({ code: 'history_pending' }, { status: 503 });
        progress.resolve('retried');
        metadataRequested.resolve();
        return Response.json(await heldDetail.promise);
      };
      const source = createRunHistorySource(createApiClient(base, fetcher), base, fetcher);
      source.watch = undefined;
      source.retryDelay = (cause) =>
        cause instanceof ApiError && cause.code === 'history_pending' ? 1 : undefined;
      const { container, close } = await renderViewer(t, source);
      const url = window.location.href;
      try {
        let observed: string | undefined;
        await act(async () => {
          observed = await progress.promise;
        });
        assert.equal(observed, version === 'v2' ? 'retained' : 'retried');
        assert.deepEqual(exactReads, version === 'v2' ? [retainedPart] : []);
        assert.equal(
          container.querySelectorAll('[data-invocation]').length,
          version === 'v2' ? 1 : 0
        );
        if (version === 'v2') {
          assert.match(renderedText(container), /canonical surviving transcript/);
          await showGraph(container);
          assert.ok(
            container.querySelector('[aria-label="Work"]')?.classList.contains('state-succeeded')
          );
          await clickButton(container, 'Show details');
          const started = () =>
            [...container.querySelectorAll('dt')].find((label) => label.textContent === 'Started')
              ?.nextElementSibling?.textContent;
          assert.equal(started(), undefined, 'private detail cannot establish the public start');
          await act(async () =>
            heldPage.resolve({
              ...page(queued, queued, 0, [], 0),
              historyRevision: 3,
              ledgerRanges: ranges,
            })
          );
          await metadataRequested.promise;
          await act(async () =>
            heldDetail.resolve({
              ...exact,
              partId: queued,
              partView: false,
              createdAt: publicStart,
              historyRevision: 3,
              ledgerRanges: ranges,
            })
          );
          await flushEffects();
          assert.equal(
            started(),
            new Date(publicStart).toLocaleString(undefined, {
              month: 'short',
              day: 'numeric',
              hour: '2-digit',
              minute: '2-digit',
            })
          );
          await clickButton(container, 'Close inspector');
        } else {
          assert.doesNotMatch(renderedText(container), /canonical surviving transcript/);
        }
        assert.equal(window.location.href, url);
        assert.doesNotMatch(renderedText(container), new RegExp(`${root}|${child}|${queued}|@v2:`));
      } finally {
        await close();
        heldDetail.resolve(exact);
        heldPage.resolve(page(queued, queued, 0, [], 0));
      }
    }
  );
}

test('embedded Steps follows a committed handoff without a menu and preserves the original request in replay', async (t) => {
  const request = {
    id: 'ask',
    text: 'Ship it?',
    signals: { choice: ['yes'] },
    output: null,
    expiresAt: 65_000,
  };
  const node = 'approval';
  const reference = ref(root, node, '1');
  const suspension: RunDetail['suspension'] = {
    reason: 'request',
    node,
    createdAt: 5_000,
    request,
  };
  const prefix = page(
    root,
    child,
    0,
    [
      { kind: 'node_started', reference },
      { kind: 'request_deferred', reference },
      {
        kind: 'vector',
        vector: { kind: 'request', ...request, node, createdAt: suspension.createdAt },
      },
      { kind: 'suspended', suspension },
    ],
    0
  );
  const exact = {
    ...definition(child, 'suspended'),
    partView: true,
    partId: root,
    graph: {
      ...doc.graph,
      root: { kind: 'verifier' as const, name: node, worker: 'builtin.request.ask@1' },
    },
  };
  const pending = new Error('Successor ledger is pending');
  const source: RunHistoryReader = {
    detail: async () => {
      throw pending;
    },
    retryDelay: (error) => (error === pending ? 1 : undefined),
    forPart: () => ({ ...source, detail: async () => exact }),
    page: async (_, after) => (after ? deferred<HistoryPage>().promise : prefix),
    watch: () => () => {},
  };
  const { container, close } = await renderViewer(t, source, root, true);
  try {
    const summary = () => container.querySelector('.run-outcome-text')?.textContent;
    const question = container.querySelector('.story-step-head');
    assert.equal(summary(), 'Continuing');
    assert.ok(question instanceof HTMLElement);
    await act(async () => question.click());
    assert.match(renderedText(container), /Handed off/);
    assert.doesNotMatch(renderedText(container), /Waiting for an answer|Answer with/);
    await clickButton(container, 'Previous event');
    assert.match(summary()!, /Waiting for a person/);
    assert.match(renderedText(container), /Waiting for an answer/);
    assert.doesNotMatch(renderedText(container), /Handed off/);
    await clickButton(container, 'Go to latest');
    assert.equal(summary(), 'Continuing');
  } finally {
    await close();
  }
});

for (const failureAt of ['definition', 'retained page'] as const)
  test(`a refused ${failureAt} is surfaced without another archive lookup`, async (t) => {
    const reads: string[] = [];
    const base = new URL('http://localhost/ui/api/');
    const fetcher: typeof fetch = async (url) => {
      const path = new URL(String(url)).pathname;
      reads.push(path);
      if (failureAt === 'retained page' && reads.length === 1)
        return Response.json({ code: 'history_pending' }, { status: 503 });
      return Response.json(
        { code: 'forbidden', message: 'History access was refused.' },
        { status: 403 }
      );
    };
    const source = createRunHistorySource(createApiClient(base, fetcher), base, fetcher);
    const { container, close } = await renderViewer(t, source, child);
    try {
      assert.match(renderedText(container), /History access was refused/);
      const address = base.pathname + 'runs/' + child;
      assert.deepEqual(
        reads,
        failureAt === 'definition' ? [address] : [address, address + '/history']
      );
    } finally {
      await close();
    }
  });

for (const pinned of [false, true])
  test(`a ${pinned ? 'pinned replay' : 'live viewer'} receives a successor on the existing subscription`, async (t) => {
    let current = root;
    let observer: HistoryObserver | undefined;
    const subscriptions: string[] = [];
    const exactReads: string[] = [];
    const source: RunHistoryReader = {
      forPart(part) {
        return {
          ...source,
          async detail(id) {
            exactReads.push(part);
            assert.equal(id, root);
            return {
              ...definition(child, 'suspended'),
              partView: true,
              partId: part,
              runtime: { ...doc.runtime, harness: 'pi', provider: 'anthropic' },
            };
          },
        };
      },
      async detail(id) {
        assert.equal(id, root);
        return definition(current, current === root ? 'suspended' : 'finished');
      },
      async page(id, after) {
        assert.equal(id, root);
        assert.equal(after, `${root}@v2:0`);
        return page(root, root, 0, [{ kind: 'run_started' }, suspended], 2);
      },
      watch(id, after, receiver) {
        subscriptions.push(id + ' ' + after);
        observer = receiver;
        return () => {};
      },
    };
    const { container, close } = await renderViewer(t, source);
    try {
      await showGraph(container);
      assert.deepEqual(subscriptions, [root + ' ' + root + '@v2:2']);
      if (pinned) await clickButton(container, 'Previous event');
      const position = () =>
        container.querySelector<HTMLInputElement>('[aria-label="History position"]')!.value;
      const original = position();
      current = child;
      await act(async () => {
        observer!.page(page(root, child, 2, [], 2));
        const final = page(child, child, 0, [continuation, terminal], 2);
        final.finished = true;
        final.observation = { state: 'complete' };
        observer!.page(final);
      });
      await flushEffects();
      assert.equal(subscriptions.length, 1);
      assert.equal(container.querySelector('[aria-label="Run parts"]'), null);
      assert.doesNotMatch(renderedText(container), /gap or inconsistent|stopped advancing/);
      if (pinned) {
        assert.equal(position(), original);
        assert.deepEqual(exactReads, [root]);
        await clickButton(container, 'Show details');
        assert.match(renderedText(container), /pi \/ anthropic/);
      } else {
        assert.ok(Number(position()) > Number(original));
        assert.match(renderedText(container), /Succeeded/i);
      }
    } finally {
      await close();
    }
  });

test('menu refresh removes provisional rows across multiple confirmed handoffs but retains older pages', () => {
  const middle = '0199f33f-3b44-7d21-9000-000000000033';
  const other = '0199f33f-3b44-7d21-9000-000000000030';
  const summary = (id: string) => ({ ...definition(id, 'finished'), runId: id, terminal: null });
  const final = { ...summary(root), currentPartId: middle, phase: 'running' };
  const merged = mergeRunPage([summary(root), summary(child), summary(middle), summary(other)], {
    runs: [final],
    nextCursor: root,
  });
  assert.deepEqual(
    merged.map((run) => [run.runId, run.currentPartId]),
    [
      [root, middle],
      [other, other],
    ]
  );
});

test('run search finds the current part and offers exact lookup for a prior or unloaded ID', () => {
  const run = { ...definition(root, 'finished'), currentPartId: child, title: 'Release review' };
  const older = '0199f33f-3b44-7d21-9000-000000000033';
  for (const query of [root, child, 'RELEASE']) {
    assert.deepEqual(searchRunMenu([run], query), { matches: [run], lookupId: undefined });
  }
  assert.deepEqual(searchRunMenu([run], ' ' + older.toUpperCase() + ' '), {
    matches: [],
    lookupId: older,
  });
  assert.deepEqual(searchRunMenu([], older.slice(0, 8)), { matches: [], lookupId: undefined });
});

test('a failed successor’s verifier link opens its own log when an earlier part reused the cursor and execution', async (t) => {
  const terminal = {
    status: 'failed' as const,
    reason: 'unhandled',
    context: {
      verifiers: [
        {
          message: 'Verifier found a problem',
          partId: child,
          cursor: 'v2:2',
          runCursor: `${child}@v2:2`,
        },
      ],
    },
  };
  const first = page(
    root,
    child,
    0,
    [
      { kind: 'node_started', reference: ref(root, 'work', '1') },
      { kind: 'safe_log', execution: '1', line: 'first part transcript' },
      suspended,
    ],
    3
  );
  const last = page(
    child,
    child,
    0,
    [
      { kind: 'node_started', reference: ref(child, 'later', '1') },
      { kind: 'safe_log', execution: '1', line: 'child verifier transcript' },
      { kind: 'terminal', result: terminal },
    ],
    3
  );
  last.finished = true;
  last.observation = { state: 'complete' };
  const source: RunHistoryReader = {
    async detail() {
      return { ...definition(child, 'finished'), terminal, cursor: last.headCursor };
    },
    async page(_, after) {
      return after === first.nextCursor ? last : first;
    },
  };
  const { container, close } = await renderViewer(t, source);
  try {
    const button = Array.from(container.querySelectorAll('button')).find((button) =>
      button.textContent?.includes('View log · v2:2')
    );
    assert.ok(button);
    await act(async () => button.click());
    const open = container.querySelector('.story-step.open');
    assert.ok(open);
    assert.match(open.textContent!, /Later/);
    assert.match(open.textContent!, /child verifier transcript/);
    assert.doesNotMatch(open.textContent!, /first part transcript/);
  } finally {
    await close();
  }
});

test('Steps and Graph navigate between original work and a later checkpoint prerequisite', async (t) => {
  const first = page(
    root,
    child,
    0,
    [
      { kind: 'node_started', reference: ref(root, 'work', '1') },
      {
        kind: 'node_completed',
        completion: { reference: ref(root, 'work', '1'), outcome: { status: 'succeeded' } },
      },
      suspended,
    ],
    3
  );
  const last = page(child, child, 0, [continuation, { kind: 'prior_execution' }, terminal], 3);
  importPriorWork(last);
  last.finished = true;
  last.observation = { state: 'complete' };
  const source: RunHistoryReader = {
    async detail() {
      return { ...definition(child, 'finished'), terminal: terminal.result };
    },
    async page(_, after) {
      return after === first.nextCursor ? last : first;
    },
  };
  const { container, close } = await renderViewer(t, source);
  try {
    const work = () =>
      Array.from(container.querySelectorAll<HTMLButtonElement>('.story-step-head')).find((node) =>
        node.textContent?.includes('Work')
      )!;
    await act(async () => work().click());
    const link = Array.from(container.querySelectorAll('button')).find(
      (node) => node.textContent === 'Show in graph'
    )!;
    await act(async () => link.click());
    await flushEffects();
    assert.match(container.querySelector('[aria-label="Run inspector"]')!.textContent!, /Work/);
    const fraction = () =>
      container.querySelector<HTMLInputElement>('[aria-label="History position"]')!;
    assert.ok(Number(fraction().value) < Number(fraction().max));
    await clickButton(container, 'Go to latest');
    const steps = Array.from(container.querySelectorAll('button')).find(
      (node) => node.textContent === 'Steps'
    )!;
    await act(async () => steps.click());
    await flushEffects();
    assert.equal(work().getAttribute('aria-expanded'), 'true');
  } finally {
    await close();
  }
});

test('the run menu reports a queued successor before native history is available', () => {
  const queued = {
    ...runDetailFixture(),
    currentPartId: 'queued-part',
    phase: 'queued',
    historyAvailable: false,
    cursor: null,
  };
  assert.equal(runMenuStatus(queued), 'Queued');
  assert.equal(runMenuStatus({ ...queued, phase: 'unavailable' }), 'History unavailable');
  // A queued run counts as active; one whose history cannot be read is neither active nor failed.
  assert.equal(runFilter(queued), 'active');
  assert.equal(runFilter({ ...queued, phase: 'unavailable' }), 'all');
});

test('one v2 viewer resolves a question in place and invalidates a cross-part rewind before queued execution', async (t) => {
  const queued = '0199f33f-3b44-7d21-9000-000000000033';
  const graph = {
    ...doc.graph,
    root: {
      name: 'run',
      kind: 'seq' as const,
      children: [
        { name: 'work', kind: 'step' as const },
        { name: 'approval', kind: 'verifier' as const, worker: 'builtin.request.ask@1' },
        { name: 'later', kind: 'step' as const },
      ],
    },
  };
  const request = {
    id: 'question',
    text: 'Ship it?',
    signals: { choice: ['yes'] },
    output: null,
    expiresAt: 65000,
  };
  const reference = ref(root, 'approval', '2');
  const waiting: RunDetail['suspension'] = {
    reason: 'request',
    node: 'approval',
    createdAt: 5000,
    request,
  };
  const original = page(
    root,
    root,
    0,
    [
      { kind: 'node_started', reference: ref(root, 'work', '1') },
      { kind: 'safe_log', execution: '1', line: 'surviving original transcript' },
      {
        kind: 'node_completed',
        completion: { reference: ref(root, 'work', '1'), outcome: { status: 'succeeded' } },
      },
      { kind: 'node_started', reference },
      { kind: 'request_deferred', reference },
      {
        kind: 'vector',
        vector: { kind: 'request', ...request, node: 'approval', createdAt: 5000 },
      },
      { kind: 'suspended', suspension: waiting },
    ],
    7
  );
  const ranges = [{ partId: root, afterCursor: 'v2:0', throughCursor: 'v2:7' }];
  Object.assign(original, { historyRevision: 1, ledgerRanges: ranges });
  let current: RunDetail = {
    ...definition(root, 'suspended'),
    graph,
    suspension: waiting,
    historyRevision: 1,
    ledgerRanges: ranges,
    cursor: `${root}@v2:7`,
    history: {
      ...doc.history,
      initialCursor: `${root}@v2:0`,
      cursor: `${root}@v2:7`,
      complete: true,
    },
  };
  let observer!: HistoryObserver;
  const queuedDetail = deferred<RunDetail>();
  const queuedDetailRequested = deferred<void>();
  let rewound = false;
  let staleDetail = true;
  const kept = page(
    root,
    queued,
    0,
    original.events.slice(0, 3).map(({ event }) => event),
    0
  );
  const remaining = [{ partId: root, afterCursor: 'v2:0', throughCursor: 'v2:3' }];
  Object.assign(kept, { historyRevision: 2, ledgerRanges: remaining });
  const empty = page(queued, queued, 0, [], 0);
  Object.assign(empty, { historyRevision: 2, ledgerRanges: remaining });
  const source: RunHistoryReader = {
    detail: async () => {
      if (!rewound) return current;
      if (staleDetail) {
        staleDetail = false;
        return current;
      }
      queuedDetailRequested.resolve();
      return queuedDetail.promise;
    },
    retryDelay: () => 1,
    page: async (_, after) => (rewound ? (after === `${queued}@v2:0` ? empty : kept) : original),
    forPart: () => ({
      ...source,
      detail: async () => ({ ...current, partId: root, partView: true }),
    }),
    watch: (_, __, next) => {
      observer = next;
      return () => {};
    },
  };
  const { container, close } = await renderViewer(t, source);
  const url = window.location.href;
  try {
    assert.equal(container.querySelectorAll('[data-invocation]').length, 2);
    const imported = (payload: object): HistoryEvent['event'] => {
      const result: HistoryEvent['event'] = { kind: 'prior_execution' };
      Object.assign(result, payload);
      return result;
    };
    const answered = page(
      child,
      child,
      0,
      [
        continuation,
        imported({
          execution: {
            execution: '1',
            node_instance: '1',
            occurrence: { node: 'work', mapIndices: [] },
            state: { Settled: { outcome: { status: 'succeeded' } } },
          },
        }),
        imported({
          execution: {
            execution: '2',
            node_instance: '2',
            occurrence: { node: 'approval', mapIndices: [] },
            state: 'Active',
          },
        }),
        {
          kind: 'vector',
          vector: {
            id: 'answered',
            kind: 'answer',
            runId: child,
            requestId: 'question',
            node: 'approval',
            createdAt: 6000,
            answer: { signals: { choice: 'yes' }, output: null },
          },
        },
        {
          kind: 'node_completed',
          completion: {
            reference: ref(child, 'approval', '2'),
            outcome: { status: 'succeeded', signals: { choice: 'yes' } },
          },
        },
        { kind: 'node_started', reference: ref(child, 'later', '3') },
        { kind: 'safe_log', execution: '3', line: 'discarded transcript' },
      ],
      7
    );
    Object.assign(answered, {
      historyRevision: 1,
      ledgerRanges: [...ranges, { partId: child, afterCursor: 'v2:0', throughCursor: 'v2:7' }],
    });
    current = {
      ...current,
      ...definition(child, 'running'),
      graph,
      historyRevision: 1,
      ledgerRanges: answered.ledgerRanges,
    };
    const oldObserver = observer;
    const handoff = page(root, child, 7, [], 7);
    Object.assign(handoff, { historyRevision: 1, ledgerRanges: answered.ledgerRanges });
    await act(async () => oldObserver.page(handoff));
    await act(async () => oldObserver.page(answered));
    await flushEffects();
    assert.equal(
      container.querySelectorAll('[data-invocation]').length,
      3,
      'question settles in its original row'
    );
    assert.match(renderedText(container), /Later/);
    const oldPage = page(
      child,
      child,
      7,
      [{ kind: 'safe_log', execution: '3', line: 'delayed discarded page' }],
      8
    );
    Object.assign(oldPage, { historyRevision: 1, ledgerRanges: answered.ledgerRanges });
    rewound = true;
    await act(async () => oldObserver.revision?.(2));
    assert.equal(
      container.querySelectorAll('[data-invocation]').length,
      0,
      'drop old buffers before queued detail is ready'
    );
    await act(async () => oldObserver.page(oldPage));
    await queuedDetailRequested.promise;
    await act(async () =>
      queuedDetail.resolve({
        ...current,
        phase: 'queued',
        suspension: undefined,
        currentPartId: queued,
        partId: queued,
        parts: [root, queued],
        cursor: `${queued}@v2:0`,
        historyRevision: 2,
        ledgerRanges: remaining,
        history: {
          ...doc.history,
          initialCursor: `${root}@v2:0`,
          cursor: `${queued}@v2:0`,
          complete: false,
        },
      })
    );
    await flushEffects();
    assert.equal(container.querySelectorAll('[data-invocation]').length, 1);
    assert.doesNotMatch(
      renderedText(container),
      /discarded transcript|delayed discarded page|Ship it\?/
    );
    const row = container.querySelector<HTMLButtonElement>('[data-invocation] .story-step-head')!;
    await act(async () => row.click());
    assert.match(renderedText(container), /surviving original transcript/);
    assert.doesNotMatch(renderedText(container), new RegExp(`${root}|${child}|${queued}|@v2:`));
    assert.equal(window.location.href, url);
    await showGraph(container);
    assert.equal(
      container.querySelector('[aria-label="Later"]')?.classList.contains('state-idle'),
      true
    );
    assert.doesNotMatch(renderedText(container), /discarded transcript|delayed discarded page/);
  } finally {
    await close();
  }
});

test('a handoff metadata refresh invalidates a rewind before the stream revision arrives', async (t) => {
  const queued = '0199f33f-3b44-7d21-9000-000000000033';
  const question = {
    id: 'approval-q',
    text: 'Keep this question?',
    signals: { decision: ['yes'] },
    output: null,
    expiresAt: Date.now() + 60000,
  };
  const suspension = {
    reason: 'request' as const,
    node: 'later',
    createdAt: Date.now(),
    request: question,
  };
  const graph = {
    ...doc.graph,
    root: {
      name: 'run',
      kind: 'seq' as const,
      children: [
        { name: 'work', kind: 'step' as const },
        { name: 'later', kind: 'verifier' as const, worker: 'builtin.request.ask@1' },
      ],
    },
  };
  const original = page(
    root,
    root,
    0,
    [
      { kind: 'node_started', reference: ref(root, 'work', '1') },
      { kind: 'safe_log', execution: '1', line: 'retained transcript' },
      {
        kind: 'node_completed',
        completion: { reference: ref(root, 'work', '1'), outcome: { status: 'succeeded' } },
      },
      { kind: 'node_started', reference: ref(root, 'later', '2') },
      { kind: 'request_deferred', reference: ref(root, 'later', '2') },
      {
        kind: 'vector',
        vector: { kind: 'request', ...question, node: 'later', createdAt: Date.now() },
      },
      { kind: 'suspended', suspension },
    ],
    7
  );
  const originalRanges = [{ partId: root, afterCursor: 'v2:0', throughCursor: 'v2:7' }];
  const answeredRanges = [
    ...originalRanges,
    { partId: child, afterCursor: 'v2:0', throughCursor: 'v2:5' },
  ];
  const remaining = [{ partId: root, afterCursor: 'v2:0', throughCursor: 'v2:3' }];
  original.historyRevision = 1;
  original.ledgerRanges = originalRanges;
  let observer!: HistoryObserver;
  let detailReads = 0;
  let rewound = false;
  const source: RunHistoryReader = {
    detail: async () => {
      detailReads++;
      if (!rewound)
        return {
          ...definition(root, 'suspended'),
          graph,
          suspension,
          historyRevision: 1,
          ledgerRanges: originalRanges,
          cursor: `${root}@v2:7`,
          history: { ...doc.history, initialCursor: `${root}@v2:0`, cursor: `${root}@v2:7` },
        };
      return {
        ...definition(queued, 'pending'),
        graph,
        historyRevision: 2,
        ledgerRanges: remaining,
        parts: [root, queued],
        cursor: `${queued}@v2:0`,
        history: { ...doc.history, initialCursor: `${root}@v2:0`, cursor: `${queued}@v2:0` },
      };
    },
    page: async (_, after) => {
      if (!rewound) return original;
      const kept = page(
        root,
        queued,
        0,
        original.events.slice(0, 3).map(({ event }) => event),
        0
      );
      kept.historyRevision = 2;
      kept.ledgerRanges = remaining;
      const empty = page(queued, queued, 0, [], 0);
      empty.historyRevision = 2;
      empty.ledgerRanges = remaining;
      return after === `${queued}@v2:0` ? empty : kept;
    },
    watch: (_, __, next) => {
      observer = next;
      return () => {};
    },
  };
  const { container, close } = await renderViewer(t, source, root, true, 'metadata-revision-view');
  const url = window.location.href;
  try {
    assert.equal(container.querySelectorAll('[data-invocation]').length, 2);
    const later = container.querySelectorAll<HTMLButtonElement>(
      '[data-invocation] .story-step-head'
    )[1];
    await act(async () => later.click());
    await showGraph(container);
    await clickButton(container, 'Previous event');
    rewound = true;
    // The answer's handoff was in flight before rewind. Its head refresh receives the
    // latest queued revision 2 definition; the stream revision event arrives later.
    const imported = (execution: object) =>
      Object.assign({ kind: 'prior_execution' } as HistoryEvent['event'], { execution });
    const oldHandoff = page(
      child,
      child,
      0,
      [
        continuation,
        imported({
          execution: '1',
          node_instance: '1',
          occurrence: { node: 'work', mapIndices: [] },
          state: { Settled: { outcome: { status: 'succeeded' } } },
        }),
        imported({
          execution: '2',
          node_instance: '2',
          occurrence: { node: 'later', mapIndices: [] },
          state: 'Active',
        }),
        {
          kind: 'vector',
          vector: {
            id: 'answer-q',
            kind: 'answer',
            runId: child,
            requestId: question.id,
            node: 'later',
            createdAt: Date.now(),
            answer: { signals: { decision: 'yes' }, output: null },
          },
        },
        {
          kind: 'node_completed',
          completion: {
            reference: ref(child, 'later', '2'),
            outcome: { status: 'succeeded', signals: { decision: 'yes' } },
          },
        },
      ],
      5
    );
    oldHandoff.historyRevision = 1;
    oldHandoff.ledgerRanges = answeredRanges;
    const oldObserver = observer;
    await act(async () => {
      const transition = page(root, child, 7, [], 5);
      transition.historyRevision = 1;
      transition.ledgerRanges = answeredRanges;
      observer.page(transition);
      observer.page(oldHandoff);
    });
    await flushEffects();
    await flushEffects();
    const saved = () => JSON.parse(window.sessionStorage.getItem('metadata-revision-view')!);
    assert.equal(
      saved().historyRevision,
      2,
      'the detail revision invalidates before any stream revision signal'
    );
    assert.equal(detailReads, 3, 'the new revision restarts the definition read');
    assert.notEqual(saved().selected, 'later');
    assert.equal(saved().execution, '');
    assert.notEqual(saved().cursor, `${root}@v2:6`);
    assert.ok(container.querySelector('[aria-label="Later"]')?.classList.contains('state-idle'));
    assert.doesNotMatch(renderedText(container), /Keep this question\?/);
    await act(async () => oldObserver.page(oldHandoff));
    await flushEffects();
    assert.equal(saved().historyRevision, 2, 'late pages cannot revive removed history');
    const steps = [...container.querySelectorAll<HTMLButtonElement>('.view-toggle button')].find(
      (button) => button.textContent === 'Steps'
    )!;
    await act(async () => steps.click());
    assert.equal(container.querySelectorAll('[data-invocation]').length, 1);
    const work = container.querySelector<HTMLButtonElement>('[data-invocation] .story-step-head')!;
    await act(async () => work.click());
    assert.match(renderedText(container), /retained transcript/);
    assert.doesNotMatch(renderedText(container), new RegExp(`${root}|${child}|${queued}|@v2:`));
    assert.equal(window.location.href, url);
  } finally {
    await close();
  }
});

test('a discarded execution bookmark opens only surviving history in the mounted viewer', async (t) => {
  const head = '0199f33f-3b44-7d21-9000-000000000033';
  const ranges = [
    { partId: root, afterCursor: 'v2:0', throughCursor: 'v2:3' },
    { partId: head, afterCursor: 'v2:0', throughCursor: 'v2:3' },
  ];
  const retained = page(
    root,
    head,
    0,
    [
      { kind: 'node_started', reference: ref(root, 'work', '1') },
      { kind: 'safe_log', execution: '1', line: 'surviving bookmark transcript' },
      {
        kind: 'node_completed',
        completion: {
          reference: ref(root, 'work', '1'),
          outcome: { status: 'succeeded' },
        },
      },
    ],
    3
  );
  const replay = page(
    head,
    head,
    0,
    [
      { kind: 'node_started', reference: ref(head, 'later', '1') },
      {
        kind: 'node_completed',
        completion: {
          reference: ref(head, 'later', '1'),
          outcome: { status: 'succeeded' },
        },
      },
      terminal,
    ],
    3
  );
  const resolved = {
    ...definition(head, 'finished'),
    parts: [root, head],
    requestedRunId: child,
    historyRevision: 3,
    ledgerRanges: ranges,
    cursor: `${head}@v2:3`,
    terminal: { status: 'succeeded' as const, output: null },
    history: {
      ...doc.history,
      initialCursor: `${root}@v2:0`,
      cursor: `${head}@v2:3`,
      complete: true,
    },
  };
  for (const part of [retained, replay])
    Object.assign(part, {
      historyRevision: 3,
      ledgerRanges: ranges,
      complete: part === replay,
      finished: part === replay,
      observation: { state: 'complete' },
    });
  const requested: string[] = [];
  const base = new URL('http://localhost/ui/api/');
  const fetcher: typeof fetch = async (url) => {
    const { pathname, searchParams } = new URL(String(url));
    requested.push(pathname + '?' + searchParams);
    assert.ok(!searchParams.has('partId'), 'discarded parts never become selectable replay');
    if (!pathname.endsWith('/history')) return Response.json(resolved);
    const after = searchParams.get('after');
    assert.ok(after === null || after === `${root}@v2:0` || after === `${head}@v2:0`);
    return Response.json(after === `${head}@v2:0` ? replay : retained);
  };
  const source = createRunHistorySource(createApiClient(base, fetcher), base, fetcher);
  source.watch = undefined;
  const { container, close } = await renderViewer(t, source, child);
  try {
    assert.doesNotMatch(renderedText(container), /Could not open|different run|discarded/i);
    assert.equal(container.querySelectorAll('[data-invocation]').length, 2);
    const first = container.querySelector<HTMLButtonElement>('[data-invocation] .story-step-head')!;
    await act(async () => first.click());
    assert.match(renderedText(container), /surviving bookmark transcript/);
    await showGraph(container);
    assert.ok(
      container.querySelector('[aria-label="Later"]')?.classList.contains('state-succeeded')
    );
    assert.ok(requested.some((path) => path.includes(encodeURIComponent(`${head}@v2:0`))));
    assert.doesNotMatch(renderedText(container), new RegExp(`${root}|${child}|${head}|@v2:`));
  } finally {
    await close();
  }
});
