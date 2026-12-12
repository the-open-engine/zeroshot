import test from 'node:test';
import assert from 'node:assert/strict';
import { act, createElement } from 'react';
import type { RunDetail } from './run-history';
import type { RunHistoryReader } from './run-history-source';
import { runDetailFixture } from './test-support';
import { flushEffects, installBrowser } from './run-history-test-support';
import { useReplayDefinition } from './use-replay-definition';

const first = '0199f33f-3b44-7d21-9000-000000000031';
const second = '0199f33f-3b44-7d21-9000-000000000033';

/** The run as one of its two parts records it; each part ran with a harness of its own. */
function detail(part: string, harness: string, historyRevision = 1): RunDetail {
  const base = runDetailFixture(first);
  return {
    ...base,
    partId: part,
    currentPartId: second,
    parts: [first, second],
    historyRevision,
    runtime: { ...base.runtime, harness },
  } as RunDetail;
}

test('the definition on view stays while another part loads, but not after a failed read', async (t) => {
  installBrowser(t);
  const { createRoot } = await import('react-dom/client');
  const container = document.createElement('div');
  document.body.append(container);
  const mount = createRoot(container);
  // A host whose read of an earlier part ends only when the test says so.
  let settle!: { resolve: (detail: RunDetail) => void; reject: (cause: Error) => void };
  const source = {
    forDefinition: () => ({
      detail: () => new Promise<RunDetail>((resolve, reject) => (settle = { resolve, reject })),
      retryDelay: () => undefined,
    }),
  } as unknown as RunHistoryReader;
  let out!: ReturnType<typeof useReplayDefinition>;
  function Probe({ run, part }: { run: RunDetail; part: string }) {
    out = useReplayDefinition(run, part, source);
    return null;
  }
  const show = async (run: RunDetail, part: string) => {
    await act(async () => mount.render(createElement(Probe, { run, part })));
    await flushEffects();
  };
  const settled = async (step: () => void) => {
    await act(async () => step());
    await flushEffects();
  };
  const read = () => [out.document?.runtime.harness, out.loading, out.error];
  try {
    await show(detail(second, 'codex'), second);
    assert.deepEqual(read(), ['codex', false, undefined]);
    // Moving into the first part: its definition is on the way, the graph on view stays.
    await show(detail(second, 'codex'), first);
    assert.deepEqual(read(), ['codex', true, undefined]);
    // A read that failed has nothing to show for that part, and says why.
    await settled(() => settle.reject(new Error('part read failed')));
    assert.deepEqual(read(), [undefined, true, 'part read failed']);
    await settled(() => out.retry());
    assert.deepEqual(read(), ['codex', true, undefined]);
    await settled(() => settle.resolve({ ...detail(first, 'claude'), partView: true }));
    assert.deepEqual(read(), ['claude', false, undefined]);
    // A rewritten history makes what was loaded stale: nothing of it is kept on view.
    await show(detail(second, 'codex', 2), first);
    assert.deepEqual(read(), [undefined, true, undefined]);
  } finally {
    await act(async () => mount.unmount());
    container.remove();
  }
});
