import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { act, createElement } from 'react';
import type { Document, GraphNode } from './domain';
import type { SavedProfiles } from './profile-calls';
import { flushEffects, installBrowser } from './run-history-test-support';
import { useCalledProfiles } from './useCalledProfiles';
import type { ProfileStore } from './workspace-services';

const done = (name: string): GraphNode => ({
  kind: 'succeed',
  name,
  output: { kind: 'record', fields: {} },
  bindings: [],
});
const profile = (name: string, root: GraphNode): Document => ({
  name,
  graph: { profile: 'full', root, initialInput: { kind: 'null' }, policy: {} },
  runtime: { harness: 'claude', provider: 'anthropic', nodes: {} },
});
// A draft that runs the saved profile `child`, and that profile opened as a draft of its own.
const parent = profile('parent', { kind: 'profile', name: 'review', profile: 'child' });
const child = profile('child', done('draft'));

/** The hook over a store that reads each saved profile with `read`. */
async function mountHook(t: TestContext, read: (name: string) => Promise<Document>) {
  installBrowser(t);
  const { createRoot } = await import('react-dom/client');
  const container = document.createElement('div');
  document.body.append(container);
  const mount = createRoot(container);
  const loads: string[] = [];
  const store = {
    load: async (name: string) => {
      loads.push(name);
      return { profile: { ...(await read(name)), id: name, isDefault: false }, revision: 'r' };
    },
  } as unknown as ProfileStore;
  let out: SavedProfiles = {};
  function Probe({ draft, version }: { draft: Document; version: number }) {
    out = useCalledProfiles(store, draft, version);
    return null;
  }
  const settle = async () => {
    await flushEffects();
    await flushEffects();
  };
  return {
    loads,
    // Before the test ends: the browser the hook was mounted in goes away with it.
    close: async () => {
      await act(async () => mount.unmount());
      container.remove();
    },
    settle,
    show: async (draft: Document, version: number) => {
      await act(async () => mount.render(createElement(Probe, { draft, version })));
      await settle();
    },
    saved: () => out.child && out.child.graph.root.name,
    out: () => out,
  };
}

test('a called profile saved while it was the open draft is read again afterwards', async (t) => {
  let stored = 'first';
  const hook = await mountHook(t, async (name) => profile(name, done(stored)));
  try {
    await hook.show(parent, 1);
    assert.equal(hook.saved(), 'first');
    // The called profile is opened, edited and saved. That draft runs no saved profile, so
    // nothing is read while it is open.
    await hook.show(child, 1);
    stored = 'second';
    await hook.show(child, 2);
    await hook.show(parent, 2);
    assert.equal(hook.saved(), 'second');
    assert.deepEqual(hook.loads, ['child', 'child']);
    // Nothing was saved since: coming back to the draft reads nothing again.
    await hook.show(child, 2);
    await hook.show(parent, 2);
    assert.deepEqual(hook.loads, ['child', 'child']);
  } finally {
    await hook.close();
  }
});

test('a reading stays on view until the next one arrives, and a failed one says so', async (t) => {
  let next: Promise<Document> = Promise.resolve(profile('child', done('first')));
  const hook = await mountHook(t, () => next);
  try {
    await hook.show(parent, 1);
    assert.equal(hook.saved(), 'first');
    let arrive!: (document: Document) => void;
    next = new Promise((resolve) => (arrive = resolve));
    await hook.show(parent, 2);
    assert.equal(hook.saved(), 'first');
    arrive(profile('child', done('second')));
    await hook.settle();
    assert.equal(hook.saved(), 'second');
    next = Promise.reject(new Error('profile was deleted'));
    await hook.show(parent, 3);
    assert.equal(hook.out().child, null);
  } finally {
    await hook.close();
  }
});
