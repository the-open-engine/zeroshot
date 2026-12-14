import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { worldPositions } from '../src/world-positions';
import { createSnapshotController } from '../src/snapshot-controller';
import { applyStatusPayload } from '../src/snapshot-state';
import { factoryById, townIdOf, attachedTownId } from '../src/repository-bindings';
import { resolveDevTarget } from '../src/dev-targets';
import { planClip } from '../src/replay-plan';
import { cameraman } from '../src/cameraman';
import type { PushHandlers, WorldSnapshot, WorldTransport } from '../src/types';
import { testState } from './state-fixture';

const fixture = JSON.parse(readFileSync(new URL('./fixtures/town-identity.json', import.meta.url), 'utf8')) as WorldSnapshot;
const now = Date.parse(fixture.at!);
const times = [Date.parse('2026-12-01T00:00:00Z'), Date.parse('2026-12-04T12:00:00Z'), now];

function permutations<T>(items: T[]): T[][] {
  return items.length ? items.flatMap((item, i) => permutations(items.filter((_, k) => k !== i)).map(rest => [item, ...rest])) : [[]];
}

test('every factory permutation preserves cold and retained positions, inspection and planned camera targets', t => {
  const state = testState();
  let push!: PushHandlers;
  const controller = createSnapshotController({ subscribePush(handlers) { push = handlers; } } as WorldTransport, state, {
    onStatusLoaded() { state.world = buildWorld(state, state.layoutCache, now); },
    onCapabilities() {}, onOffline() {}, rebuildWorld() {},
    closeInspect() { assert.fail('a shuffled snapshot must not close inspection'); },
  });
  t.after(controller.start());
  push.onStatus!(structuredClone(fixture));
  const target = resolveDevTarget(state, 'repo:mill').selection;
  state.inspect = target;
  const townId = target.townId!;
  const live = worldPositions(state.world!);
  const appearance = state.world!.compounds.map(c => [c.townId, c.appearanceSeed]);
  const cold = times.map(at => worldPositions(buildWorld(state, createLayoutCache(), now, at)));
  state.tlLive = false;
  state.tlWinDays = 0;
  const clip = planClip({ state, actions: { rebuildWorld() { state.world = buildWorld(state, state.layoutCache, now); } } }, 450, { w: 1000, h: 700 });
  assert.ok(clip.shots);
  const film = cameraman(state, clip.shots);
  const shot = Array.from({ length: clip.shots.count }, (_, i) => i).find(i => clip.shots!.subject(i).includes(townId));
  assert.notEqual(shot, undefined, 'fixture must actually direct the camera at the selected town');
  film(shot!);
  const camera = () => [state.cam.x, state.cam.y, state.cam.scale, state.cam.targetX, state.cam.targetY, state.cam.targetScale];
  const plannedCamera = camera();
  state.tlLive = true;
  state.focusTownId = townId;
  const orders = permutations(fixture.factories!);
  // Cold rebuilds cost six worlds per order: the reversed order and one starting elsewhere cover discovery order.
  const coldOrders = new Set([orders.length - 1, orders.length >> 1]);
  orders.forEach((factories, order) => {
    // The push is applied immediately, without export's history hold.
    push.onStatus!({ ...structuredClone(fixture), factories: structuredClone(factories) });
    assert.deepEqual(worldPositions(state.world!), live);
    assert.deepEqual(state.world!.compounds.map(c => [c.townId, c.appearanceSeed]), appearance);
    assert.equal(state.inspect, target);
    assert.equal(state.inspect.townId, townId);
    assert.equal(factoryById(state.factories, state.focusTownId).factory, 'mill');
    assert.equal(resolveDevTarget(state, 'repo:mill').selection.townId, townId);
    film(shot!);
    assert.deepEqual(camera(), plannedCamera);
    assert.ok(state.shot!.subjects.has(townId));
    if (!coldOrders.has(order)) return;
    const fresh = testState();
    applyStatusPayload(fresh, { ...fixture, factories: structuredClone(factories) });
    times.forEach((at, i) => {
      assert.deepEqual(worldPositions(buildWorld(fresh, createLayoutCache(), now, at)), cold[i]);
      assert.deepEqual(worldPositions(buildWorld(state, state.layoutCache, now, at)), cold[i]);
    });
  });
});

test('identity uses repository IDs, preserves legacy roots, and distinguishes explicit checkouts', () => {
  const remote = { factory: 'old', kind: 'repo', repoId: 'forge/team/repo' };
  assert.equal(townIdOf(remote), townIdOf({ ...remote, factory: 'new' }));
  const auto = { ...remote, auto: true, repoRoot: '/old' };
  assert.equal(townIdOf(auto), townIdOf({ ...auto, factory: 'alias', repoRoot: '/new' }));
  const legacy = { factory: 'app', kind: 'repo', auto: true, repoRoot: '/one/app' };
  assert.equal(townIdOf(legacy), townIdOf({ ...legacy, factory: 'one/app' }));
  assert.notEqual(townIdOf(legacy), townIdOf({ ...legacy, repoRoot: '/two/app' }));
  const checkouts = ['/a', '/b'].map(repoRoot => ({ ...remote, factory: repoRoot, repoRoot }));
  assert.notEqual(townIdOf(checkouts[0]), townIdOf(checkouts[1]));
  assert.equal(attachedTownId(checkouts, { repoId: remote.repoId }), '');
  assert.equal(attachedTownId([...checkouts].reverse(), { repoId: remote.repoId, attachedTo: '/a' }), townIdOf(checkouts[0]));
});

test('equal founding dates, duplicate display names and meta cycles never use discovery order', () => {
  const factories = [
    { factory: 'same', kind: 'repo', repoId: 'repo:b', settlement: { totalLoc: 100, firstAt: '2026-12-01' } },
    { factory: 'same', kind: 'repo', repoId: 'repo:a', settlement: { totalLoc: 100, firstAt: '2026-12-01' } },
    { factory: 'one', kind: 'factory', repoId: 'repo:one', targets: ['two'], settlement: { totalLoc: 100 } },
    { factory: 'two', kind: 'factory', repoId: 'repo:two', targets: ['one'], settlement: { totalLoc: 100 } },
  ];
  const positions = permutations(factories).map(order => {
    const state = testState();
    applyStatusPayload(state, { ...structuredClone(fixture), factories: order });
    return worldPositions(buildWorld(state, createLayoutCache(), now));
  });
  for (const result of positions) assert.deepEqual(result, positions[0]);
  assert.equal(positions[0].filter(p => p.kind === 'town').length, 2, 'same names with different repository IDs are separate towns');
});

// Locale collation treats these different IDs as equal; placement still needs a total order.
test('Unicode-equivalent repository IDs keep distinct tower placements under reversal', () => {
  const data = structuredClone(fixture);
  data.factories![2].repoId = 'repo:é';
  data.factories![3].repoId = 'repo:e\u0301';
  const state = testState();
  applyStatusPayload(state, data);
  const before = worldPositions(buildWorld(state, createLayoutCache(), now));
  applyStatusPayload(state, { ...data, factories: [...data.factories!].reverse() });
  assert.deepEqual(worldPositions(buildWorld(state, createLayoutCache(), now)), before);
});
