import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { SnapshotTransport } from '../src/snapshot-transport';
import { createSnapshotController } from '../src/snapshot-controller';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { timelineSpan } from '../src/timeline-state';
import { testState } from './state-fixture';
import type { WorldSnapshot } from '../src/types';

const fixture = JSON.parse(readFileSync(new URL('fixtures/agent-collisions.json', import.meta.url), 'utf8'));
fixture.factories[0].settlement.timeline = [
  { at: '2026-12-07T10:00:00Z', loc: 5000, total: 100, folders: [{ name: 'src', loc: 4000, files: 20 }] },
  { at: fixture.at, loc: 9500, total: 256, folders: fixture.factories[0].folders },
];
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}
const base = 'http://localhost:5174/';

test('a static snapshot starts no polling and preserves live, scrubbed and exported worlds', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
  const requests: string[] = [];
  const transport = new SnapshotTransport('/tests/fixtures/agent-collisions.json', async (url, init) => {
    requests.push(String(url));
    assert.equal(init?.redirect, 'error');
    return Response.json({ ...fixture, host: { localActions: true, chat: true, village: true } });
  }, base);
  const state = testState(transport.capabilities);
  const loaded = deferred<void>();
  const stop = createSnapshotController(transport, state, {
    onStatusLoaded() { loaded.resolve(); },
    onCapabilities() {}, onOffline() { assert.fail('offline'); }, closeInspect() {}, rebuildWorld() {},
  }).start();
  await loaded.promise;
  t.mock.timers.tick(120_000);
  const saved = await transport.fetchStatus();
  assert.deepEqual(saved.host, { localActions: false, chat: false, village: false });
  assert.equal(state.capabilities.recording, true);
  assert.deepEqual(await transport.fetchSkins(), { skins: [] });
  assert.deepEqual(requests, [base + 'tests/fixtures/agent-collisions.json']);
  const reference = Object.assign(testState(), structuredClone(fixture), { lastAt: fixture.at, focusTownId: state.focusTownId });
  assert.deepEqual(timelineSpan(state), timelineSpan(reference));
  assert.ok(timelineSpan(state));
  // Equal state builds equal worlds; live and one scrubbed epoch show the static state matches.
  for (const frac of [null, 0.5]) {
    for (const target of [state, reference]) {
      target.tlLive = frac === null;
      target.tlFrac = frac ?? 1;
    }
    assert.deepEqual(buildWorld(state, createLayoutCache(), Date.parse(fixture.at)),
      buildWorld(reference, createLayoutCache(), Date.parse(fixture.at)));
  }
  stop();
});

test('static transport reports load errors to callers and the controller without retrying or calling live endpoints', async () => {
  for (const response of [() => new Response(null, { status: 404 }), () => Response.json({}),
    () => Response.json({ ...fixture, schemaVersion: 2 })]) {
    let calls = 0;
    const transport = new SnapshotTransport('/bad.json', async () => { calls++; return response(); }, base);
    const error = deferred<string>();
    transport.subscribePush({ onStatus() { assert.fail('invalid status'); }, onError: error.resolve });
    assert.ok(await error.promise);
    await assert.rejects(transport.fetchStatus());
    assert.equal(calls, 1);
  }
  for (const url of ['https://other.example/map.json', 'data:application/json,{}', '//other.example/map.json']) {
    await assert.rejects(new SnapshotTransport(url, async () => { assert.fail('remote fetch'); }, base).fetchStatus(), /origin/);
  }
  // The controller reports a missing snapshot as offline.
  {
    const transport = new SnapshotTransport('/missing.json', async () => new Response(null, { status: 404 }), base);
    const offline = deferred<void>();
    const stop = createSnapshotController(transport, testState(transport.capabilities), {
      onStatusLoaded() { assert.fail('missing snapshot loaded'); },
      onCapabilities() {}, onOffline() { offline.resolve(); }, closeInspect() {}, rebuildWorld() {},
    }).start();
    await offline.promise;
    stop();
  }
});

test('disposal ignores an in-flight static request', async () => {
  const result = deferred<Response>();
  const transport = new SnapshotTransport('/map.json', () => result.promise, base);
  const stop = transport.subscribePush({ onStatus(_snapshot: WorldSnapshot) { assert.fail('disposed status'); } });
  stop();
  result.resolve(Response.json(fixture));
  await transport.fetchStatus();
});
