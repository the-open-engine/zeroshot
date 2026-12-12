import test from 'node:test';
import assert from 'node:assert/strict';
import { act, createElement } from 'react';
import { createRoot } from 'react-dom/client';
import { useHistoryFeed } from './use-history-feed';
import {
  finishRunHistory,
  type HistoryEvent,
  type HistoryPage,
  type RunDetail,
} from './run-history';
import { readV5Detail, readV5Page } from './history-v5';
import type { HistoryObserver } from './history-stream';
import type { RunHistoryReader } from './run-history-source';
import { installBrowser } from './run-history-test-support';
import { position, v5Detail } from './v5-test-support';
import { runMenuStatus } from './run-menu';

const id = 'original-run';
const oldDefinition = position(0, 'before-answer');
const newDefinition = position(0, 'after-answer');
const before = position(2, 'before-answer');
const after = position(1, 'after-answer');
const suspension = {
  reason: 'request' as const,
  node: 'approval',
  createdAt: 1000,
  request: {
    id: 'question',
    text: 'Approve?',
    node: 'approval',
    createdAt: 1000,
    expiresAt: 9_000_000_000_000,
    signals: {},
    output: { kind: 'null' },
  },
};
const suspendedRecord: HistoryEvent = {
  cursor: before,
  definitionPosition: oldDefinition,
  event: { kind: 'suspended', suspension },
};
const startedRecord: HistoryEvent = {
  cursor: after,
  definitionPosition: newDefinition,
  event: { kind: 'run_started' },
};
function detail(resumed: boolean): RunDetail {
  return readV5Detail(
    {
      ...v5Detail(id),
      phase: resumed ? 'running' : 'suspended',
      terminal: null,
      suspension: resumed ? undefined : suspension,
      definitionPosition: resumed ? newDefinition : oldDefinition,
      cursor: resumed ? after : before,
      history: {
        initialCursor: oldDefinition,
        cursor: resumed ? after : before,
        complete: !resumed,
        limitations: [],
      },
      observation: { state: resumed ? 'active' : 'complete' },
    },
    id
  );
}
function page(resumed: boolean, empty = false): HistoryPage {
  const cursor = resumed && !empty ? after : before;
  const result = {
    version: 2,
    projectionVersion: 2,
    historyRevision: 1,
    runId: id,
    definitionPosition: resumed ? newDefinition : oldDefinition,
    headDefinitionPosition: resumed ? newDefinition : oldDefinition,
    afterCursor: resumed ? before : oldDefinition,
    events: empty
      ? []
      : resumed
        ? [startedRecord]
        : [
            {
              cursor: position(1, 'before-answer'),
              definitionPosition: oldDefinition,
              event: { kind: 'suspend_requested' },
            },
            suspendedRecord,
          ],
    nextCursor: cursor,
    headCursor: cursor,
    complete: true,
    finished: !resumed,
    observation: { state: resumed ? 'active' : 'complete' },
    control: [],
  };
  return readV5Page(result, id, result.afterCursor);
}

for (const empty of [false, true]) {
  test(`a v5 answer handoff keeps old suspension requests cleared after ${empty ? 'an empty' : 'a populated'} page`, async (t) => {
    installBrowser(t);
    let resumed = false;
    let observer: HistoryObserver | undefined;
    let feed: ReturnType<typeof useHistoryFeed> | undefined;
    const source: RunHistoryReader = {
      detail: async () => detail(resumed),
      page: async () => page(false),
      watch: (_id, _after, next) => {
        observer = next;
        return () => {};
      },
    };
    const callbacks = { onLoad() {}, onReset() {}, onOpen() {}, onMissing() {} };
    function Probe() {
      feed = useHistoryFeed(id, source, callbacks);
      return null;
    }
    const container = document.createElement('div');
    const mount = createRoot(container);
    try {
      await act(async () => mount.render(createElement(Probe)));
      assert.equal(feed?.run?.phase, 'suspended');
      assert.ok(observer);
      resumed = true;
      await act(async () => observer!.page(page(true, empty)));
      assert.equal(feed?.error, '');
      assert.equal(feed?.run?.phase, 'running');
      assert.equal(feed?.run?.suspension, undefined);
      assert.equal(feed?.run?.definitionPosition, newDefinition);
      let cursor = empty ? before : after;
      for (const [sequence, kind, requested] of [
        [2, 'safe_log', false],
        [3, 'safe_log', false],
        [4, 'suspend_requested', true],
        [5, 'safe_log', true],
      ] as const) {
        const next = position(sequence, 'after-answer');
        const update = readV5Page(
          {
            ...page(true),
            afterCursor: cursor,
            events: [
              {
                cursor: next,
                definitionPosition: newDefinition,
                event:
                  kind === 'suspend_requested'
                    ? { kind }
                    : { kind, execution: 1, stream: 'stdout', line: 'Continued work' },
              },
            ],
            nextCursor: next,
            headCursor: next,
          },
          id,
          cursor
        );
        await act(async () => observer!.page(update));
        assert.equal(feed?.error, '');
        assert.equal(feed?.run?.suspendRequested, requested);
        assert.equal(runMenuStatus(feed!.run!), requested ? 'Suspension requested' : 'Running');
        cursor = next;
      }
    } finally {
      await act(async () => mount.unmount());
    }
  });
}

test('v5 settlement scans only the current occurrence, including before metadata refresh', () => {
  for (const refreshed of [false, true]) {
    for (const previous of [
      suspendedRecord,
      {
        ...suspendedRecord,
        event: { kind: 'terminal', result: { status: 'succeeded' as const, output: 'old' } },
      },
    ]) {
      const failure = { reason: 'runtime_lost' as const, atCursor: after };
      const finished = finishRunHistory(detail(refreshed), [previous, startedRecord], {
        headCursor: after,
        headDefinitionPosition: newDefinition,
        runtimeFailure: failure,
        observation: { state: 'incomplete' },
      });
      assert.equal(finished.phase, 'finished');
      assert.equal(finished.suspension, undefined);
      assert.deepEqual(finished.terminal, { status: 'failed', reason: 'runtime_lost' });
      assert.equal(finished.history.complete, false);
    }
  }
});

test('a new suspension survives empty pages while its definition is still loading', async (t) => {
  installBrowser(t);
  let observer: HistoryObserver | undefined;
  let feed: ReturnType<typeof useHistoryFeed> | undefined;
  let resolveDetail: ((value: RunDetail) => void) | undefined;
  let reads = 0;
  const source: RunHistoryReader = {
    detail: async () =>
      ++reads === 1
        ? detail(false)
        : new Promise((resolve) => {
            resolveDetail = resolve;
          }),
    page: async () => page(false),
    watch: (_id, _after, next) => {
      observer = next;
      return () => {};
    },
  };
  const callbacks = { onLoad() {}, onReset() {}, onOpen() {}, onMissing() {} };
  function Probe() {
    feed = useHistoryFeed(id, source, callbacks);
    return null;
  }
  const mount = createRoot(document.createElement('div'));
  try {
    await act(async () => mount.render(createElement(Probe)));
    const nextSuspension = {
      ...suspension,
      request: { ...suspension.request, id: 'fresh-question' },
    };
    const nextPage = page(true);
    nextPage.events = [
      { ...startedRecord, event: { kind: 'suspended', suspension: nextSuspension } },
    ];
    await act(async () => observer!.page(nextPage));
    assert.equal(feed?.run?.phase, 'suspended');
    assert.equal(feed?.run?.suspension?.request?.id, 'fresh-question');
    await act(async () => observer!.page({ ...nextPage, events: [], afterCursor: after }));
    assert.equal(feed?.run?.suspension?.request?.id, 'fresh-question');
    await act(async () => resolveDetail!(detail(true)));
    assert.equal(feed?.run?.definitionPosition, newDefinition);
    assert.equal(feed?.run?.suspension?.request?.id, 'fresh-question');
  } finally {
    await act(async () => mount.unmount());
  }
});
