import type { WorldSnapshot } from '../src/types';
import { townIdOf } from '../src/repository-bindings';
import { testState } from './state-fixture';
import assert from 'node:assert/strict';
import test from 'node:test';
import { EmbeddedTransport, LoopbackTransport } from '../src/transport';
import { createSnapshotController } from '../src/snapshot-controller';

const initial: WorldSnapshot = {
  at: '2026-01-10', factories: [], expeditions: [], expeditionTimeline: [],
  externalAgents: [], externalAgentTimeline: [], relations: [],
};

test('refresh loads newly recorded history relative to the mounted player', async () => {
  const requests: string[] = [];
  const transport = new LoopbackTransport(async (url, init) => {
    requests.push(`${init?.method ?? 'GET'} ${url}`);
    return Response.json(init ? {ok:true} : initial);
  });
  await transport.fetchStatus();
  await transport.refreshHistory();
  assert.deepEqual(requests, ['GET status.json', 'POST api/refresh']);
  transport.applyHost({ ...initial, host: { localActions: false } });
  await assert.rejects(transport.refreshHistory());
  assert.equal(requests.length, 2);
});

function parentFrame() {
  const events = new EventTarget();
  const sent: { type: string; payload?: unknown }[] = [];
  const parent = { postMessage(message) { sent.push(message); } } as Window;
  const host = { parent, addEventListener: events.addEventListener.bind(events), removeEventListener: events.removeEventListener.bind(events) };
  function push(type: string, payload: unknown, source: Window | null = parent) {
    const event = Object.assign(new Event('message'), { source, origin: source ? 'https://world.example' : '', data: { type: `zeroshot-world:${type}`, payload } });
    events.dispatchEvent(event);
  }
  return { transport: new EmbeddedTransport(host, 'https://world.example'), push, sent };
}

test('embed rejects foreign data and cannot be turned into a local control surface', async () => {
  const { transport, push } = parentFrame();
  const statuses: WorldSnapshot[] = [];
  const off = transport.subscribePush({onStatus: s => statuses.push(s)});
  push('capabilities', { localActions: true, chat: true, recording: false });
  push('status', initial, null);
  assert.equal(statuses.length, 0);
  push('status', initial);
  assert.deepEqual(statuses, [initial]);
  assert.equal(transport.capabilities.recording, false);
  assert.equal(transport.capabilities.localActions, false);
  assert.equal(transport.capabilities.chat, false);
  off();
  push('status', initial);
  assert.equal(statuses.length, 1);
});

test('pushed status wins over an older HTTP response and reconnect fallback is bounded', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = testState();
  let resolve!: (data: WorldSnapshot) => void;
  let receive!: (data: WorldSnapshot) => void;
  let connection!: (open: boolean) => void;
  let pulls = 0;
  let closed = false;
  const transport = new LoopbackTransport();
  transport.fetchStatus = () => { pulls++; return new Promise(r => { resolve = r; }); };
  transport.subscribeStatus = (status, open) => {
    receive = status; connection = open;
    return () => { closed = true; };
  };
  const ctrl = createSnapshotController(transport, state, {
    onStatusLoaded() {}, onCapabilities() {},
    onOffline() {}, closeInspect() { assert.fail('selection was closed'); }, rebuildWorld() {},
  });
  const stop = ctrl.start();
  t.mock.timers.tick(150); // Initial stream is late enough to start the HTTP fallback.
  connection(true);
  receive({ ...initial, at: 'new', factories: [{ factory: 'demo' }] });
  resolve({ ...initial, at: 'old' });
  await Promise.resolve();
  assert.equal(state.lastAt, 'new');
  t.mock.timers.tick(2500);
  assert.equal(pulls, 1, 'healthy SSE should suppress status polling');
  connection(false);
  t.mock.timers.tick(2500);
  assert.equal(pulls, 2, 'failed SSE should fall back within 2.5 seconds');
  stop();
  resolve({ ...initial, at: 'after-stop' });
  receive({ ...initial, at: 'late-push' });
  await Promise.resolve();
  assert.equal(state.lastAt, 'new');
  assert.equal(closed, true);
});

test('updated history keeps camera, selection identity and last inspected agent on completion', () => {
  const { transport, push } = parentFrame();
  const state = testState(transport.capabilities);
  const ctrl = createSnapshotController(transport, state, {
    onStatusLoaded() {}, onCapabilities() {},
    onOffline() {}, closeInspect() { assert.fail('live status closed drawer'); }, rebuildWorld() {},
  });
  const stop = ctrl.start();
  const agent = { id: 'a1', title: 'Worker', attachedTo: 'demo', state: 'working' };
  push('status', { ...initial, factories: [{ factory: 'demo' }], externalAgents: [agent] });
  state.cam.x = 123; state.cam.scale = 2; state.cam.targetY = 456;
  const camera = { ...state.cam };
  state.focusTownId = townIdOf(state.factories[0]);
  state.inspect = { kind: 'external', townId: townIdOf(state.factories[0]), agentId: 'a1' };
  state.expanded.add('keep');
  const inspection = state.inspect;
  push('status', { ...initial, factories: [{ factory: 'other' }, { factory: 'demo' }] });
  assert.equal(state.inspect, inspection);
  assert.equal(state.inspect.townId, townIdOf(state.factories[1]));
  assert.equal(state.focusTownId, townIdOf(state.factories[1]));
  assert.deepEqual(state.inspect.lastAgent, agent);
  assert.deepEqual([...state.expanded], ['keep']);
  assert.deepEqual(state.cam, camera);
  assert.deepEqual(state.externalAgents, [], 'stopped selection must not create a phantom map agent');
  stop();
});

test('v1 keeps a selected repository and its run together across a rename and reorder', async () => {
  const { readFileSync } = await import('node:fs');
  const { activeExpsFor } = await import('../src/selectors');
  const { transport, push, sent } = parentFrame();
  const state = testState(transport.capabilities);
  const closeInspect = () => { state.inspect = null; };
  const controller = createSnapshotController(transport, state, {
    onStatusLoaded() {}, onCapabilities() {}, onOffline() {}, closeInspect, rebuildWorld() {},
  });
  const stop = controller.start();
  const data = JSON.parse(readFileSync(new URL('../../core/tests/fixtures/world-v1.json', import.meta.url), 'utf8'));
  push('status', data);
  assert.deepEqual(activeExpsFor(state, state.factories[0]), []);
  assert.equal(activeExpsFor(state, state.factories[1])[0].run, 'run-42');
  state.focusTownId = townIdOf(state.factories[1]);
  state.inspect = { kind: 'factory', townId: townIdOf(state.factories[1]) };
  push('status', { ...data, factories: [{ ...data.factories[1], factory: 'renamed' }, data.factories[0]] });
  assert.equal(state.focusTownId, townIdOf(state.factories[0]));
  assert.equal(state.inspect.townId, townIdOf(state.factories[0]));
  assert.equal(activeExpsFor(state, state.factories[0])[0].run, 'run-42');
  push('status', { ...data, schemaVersion: 2 });
  assert.equal(sent.at(-1)?.type, 'zeroshot-world:error');
  assert.equal(state.factories[0].factory, 'renamed');
  push('status', { ...data, factories: [data.factories[0]] });
  assert.equal(state.inspect, null);
  assert.equal(state.focusTownId, '');
  stop();
});

test('toolbar links resolve under the map origin and reject malformed or external destinations', async () => {
  const { hostLinkUrl } = await import('../src/host-link');
  const origin = 'https://viewer.example/world/';
  const link = (href: string) => hostLinkUrl({ label: 'Connect a machine', href }, origin)?.href;
  assert.equal(link('/sync/setup'), 'https://viewer.example/sync/setup');
  for (const value of ['//outside.example/path', 'javascript:void(0)', '/\\outside.example/path', '']) {
    assert.equal(link(value), undefined);
  }
});

test('embedded transport bridges village tiles when host enables them', async () => {
  const { transport, push, sent } = parentFrame();
  const off = transport.subscribePush({});
  await assert.rejects(transport.fetchVillage('demo'), /Village is disabled/);
  push('capabilities', { village: true, chat: true });
  const pending = transport.fetchVillage('demo', 'v1', [0], ['src'], { repoId: 'forge.example/team/demo', grouping: 'folders' });
  const req = sent.at(-1);
  assert.equal(req?.type, 'zeroshot-world:village-request');
  const payload = req?.payload as { id: number; repo: string; repoId: string; grouping: string; version: string; tiles: number[]; paths: string[] };
  assert.equal(payload.repoId, 'forge.example/team/demo');
  assert.equal(payload.grouping, 'folders');
  const page = { version: 'v1', tiles: {}, locations: {} };
  push('village-result', { id: payload.id, page });
  assert.deepEqual(await pending, page);

  off();
});
