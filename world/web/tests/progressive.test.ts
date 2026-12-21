import { townIdOf, factoryById } from '../src/repository-bindings';
import assert from 'node:assert/strict';
import test from 'node:test';
import { createSnapshotController } from '../src/snapshot-controller';
import { buildWorld, createLayoutCache, getStaticWorldLayout } from '../src/layout/world';
import { replayEpoch, timelineSpan } from '../src/timeline-state';
import { testState } from './state-fixture';
import type { Factory } from '../src/factory-types';
import type { PushHandlers, WorldSnapshot, WorldTransport } from '../src/types';

function repo(name: string, oldest = '2026-12-01', loc = 0): Factory {
  return { factory: name, kind: 'repo', repoRoot: `/${name}`, folders: [{ name: 'src', loc, files: 1 }],
    settlement: { totalCommits: 256, totalLoc: loc, timeline: [
      { at: oldest, total: 1, totalLoc: 0 }, { at: '2026-12-07', total: 256, totalLoc: loc },
    ] } };
}
function snapshot(factories: Factory[], hydrating = true): WorldSnapshot {
  return { schemaVersion: 1, at: '2026-12-08', defaultFocus: 0, hydrating, factories,
    expeditions: [], expeditionTimeline: [], externalAgents: [], externalAgentTimeline: [], relations: [] };
}

test('backfill preserves replay date, camera and inspector across reordered snapshots', () => {
  let push: PushHandlers;
  const state = testState();
  const transport = { subscribePush(handlers: PushHandlers) { push = handlers; return () => {}; } } as WorldTransport;
  const firstLoads: boolean[] = [];
  createSnapshotController(transport, state, {
    onStatusLoaded: (_, first) => firstLoads.push(first), onCapabilities() {},
    onOffline: () => assert.fail(), closeInspect: () => assert.fail(), rebuildWorld() {},
  }).start();
  push!.onStatus!(snapshot([repo('one'), repo('two')]));
  state.inspect = { kind: 'folder', townId: townIdOf(state.factories[0]), folder: state.factories[0].folders![0] };
  state.tlLive = false;
  state.tlFrac = .6;
  state.cam = { ...state.cam, x: 212, y: 312, targetX: 212, targetY: 312, scale: 2, targetScale: 2, userMoved: true };
  const camera = { ...state.cam };
  const epoch = replayEpoch(state);
  push!.onStatus!(snapshot([repo('two'), repo('one', '2020-01-01', 90000)], false));
  assert.deepEqual(firstLoads, [true, false]);
  assert.equal(state.focusTownId, townIdOf(state.factories[1]));
  assert.equal(state.inspect.townId, townIdOf(state.factories[1]));
  assert.equal(state.inspect.folder.loc, 90000);
  assert.equal(replayEpoch(state), epoch);
  assert.deepEqual(state.cam, camera);
  assert.equal(state.loading, false);
});

test('the regional map is a pure function of the snapshot: LOC growth keeps towns in place and a cold load matches', () => {
  const state = testState();
  const factories = [repo('one'), repo('two'), repo('three')];
  factories[1].repoRoot = factories[0].repoRoot;
  const opts = { factories, projectTowns: factories.map(townIdOf), metaTowns: [], visRels: [], freeRepos: [] };
  const before = getStaticWorldLayout(state.layoutCache, opts);
  assert.notEqual(before.slotsByTown.get(townIdOf(factories[0]))!.cx, before.slotsByTown.get(townIdOf(factories[1]))!.cx);
  const updated = factories.map(f => ({ ...repo(f.factory, '2020-01-01', 90000), repoRoot: f.repoRoot }));
  const after = getStaticWorldLayout(state.layoutCache, { ...opts, factories: updated });
  for (const [townId, slot] of before.slotsByTown) {
    const current = after.slotsByTown.get(townId)!;
    assert.deepEqual([current.cx, current.cy], [slot.cx, slot.cy]);
    assert.equal(current.allSlots[0].fl.loc, 90000);
    assert.ok(current.liveMat > slot.liveMat);
  }
  const related = { ...opts, factories: updated, visRels: [{ from: 'one', to: 'three', weight: 99 }] };
  const warm = getStaticWorldLayout(state.layoutCache, related);
  const cold = getStaticWorldLayout(createLayoutCache(), related);
  const places = (l: typeof warm) => [...l.slotsByTown].map(([t, s]) => [t, s.cx, s.cy, s.allSlots.map(d => [d.x, d.y])]);
  assert.deepEqual(places(warm), places(cold), 'a long-open tab and a fresh load draw the same map');
});

test('interactive hydration continues polling quickly until the final snapshot', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  let calls = 0;
  const transport = {
    async fetchStatus() { calls++; return snapshot([repo('one')], calls < 2); },
    capabilities: testState().capabilities, async fetchSkins() { return { skins: [] }; },
  } as WorldTransport;
  const controller = createSnapshotController(transport, testState(), {
    onStatusLoaded() {}, onCapabilities() {}, onOffline: () => assert.fail(),
    closeInspect: () => assert.fail(), rebuildWorld() {},
  });
  t.after(controller.start());
  await controller.loadStatus();
  assert.equal(calls, 1);
  t.mock.timers.tick(249);
  assert.equal(calls, 1);
  t.mock.timers.tick(1);
  await Promise.resolve();
  assert.equal(calls, 2);
  t.mock.timers.tick(60000);
  assert.equal(calls, 2);
});

test('the shared map is usable while history loads and keeps its selected repository', async t => {
  const state = testState();
  state.onlyWorked24h = true;
  const now = new Date().toISOString();
  const repos = [repo('one'), repo('two')];
  const historical = { id: 'finished', title: 'finished', attachedTo: 'two', lastActive: now };
  const full = { ...snapshot(repos), at: now, externalAgentTimeline: [historical] };
  let resolve!: (s: WorldSnapshot) => void;
  const response = new Promise<WorldSnapshot>(r => { resolve = r; });
  const transport = { fetchStatus: () => response, capabilities: testState().capabilities, async fetchSkins() { return { skins: [] }; } } as WorldTransport;
  const controller = createSnapshotController(transport, state, {
    onStatusLoaded() {}, onCapabilities() {}, onOffline: () => assert.fail(),
    closeInspect: () => assert.fail(), rebuildWorld() {},
  });
  t.after(controller.start(full));
  assert.equal(state.factories.length, 2);
  assert.equal(state.lastWorkByRepo.get('two'), Date.parse(now));
  assert.equal(timelineSpan(state), null);
  state.inspect = { kind: 'factory', townId: townIdOf(state.factories[1]) };
  resolve({ ...full, factories: [...repos].reverse() });
  await controller.loadStatus();
  assert.equal(state.inspect.townId, townIdOf(state.factories[0]));
  assert.ok(timelineSpan(state));
  assert.deepEqual(state.externalAgentTimeline, [historical]);
});

test('identical auto repos exchanging labels keep root positions, selection and camera', () => {
  let push: PushHandlers;
  const state = testState();
  const transport = { subscribePush(handlers: PushHandlers) { push = handlers; return () => {}; } } as WorldTransport;
  const opts = () => ({factories: state.factories, projectTowns:state.factories.map(townIdOf), metaTowns:[], visRels:[], freeRepos:[]});
  createSnapshotController(transport, state, {
    onStatusLoaded() {}, onCapabilities() {}, onOffline: () => assert.fail(),
    closeInspect: () => assert.fail('selection should stay attached to the same root'), rebuildWorld() {},
  }).start();
  const auto = (name: string, root: string): Factory => ({...repo(name, '2026-12-01', 100), auto:true, repoRoot:root});
  push!.onStatus!(snapshot([auto('app','/one/team/app'), auto('team/app','/two/team/app')], false));
  const before = getStaticWorldLayout(state.layoutCache, opts());
  state.focusTownId = townIdOf(state.factories[0]);
  state.inspect = {kind:'folder', townId: townIdOf(state.factories[0]), folder:state.factories[0].folders![0]};
  state.cam.x = 125;
  state.cam.y = 250;
  const camera = {...state.cam};
  push!.onStatus!(snapshot([auto('app','/two/team/app'), auto('team/app','/one/team/app')], false));
  const after = getStaticWorldLayout(state.layoutCache, opts());
  assert.notEqual(after, before, 'changing roots must invalidate an otherwise identical cache key');
  for (const [townId, old] of before.slotsByTown) {
    const next = after.slotsByTown.get(townId)!;
    assert.deepEqual([next.cx,next.cy], [old.cx,old.cy]);
    assert.deepEqual(next.allSlots.map(s=>[s.x,s.y]),old.allSlots.map(s=>[s.x,s.y]));
  }
  assert.equal(state.focusTownId,townIdOf(state.factories[1]));
  assert.equal(state.inspect.townId,townIdOf(state.factories[1]));
  assert.equal(factoryById(state.factories, state.inspect.townId).repoRoot,'/one/team/app');
  assert.deepEqual(state.cam,camera);
});

test('hydrating stage does not freeze unhydrated positions or create crossing roads when relations settle', () => {
  const state = testState();
  const names = ['alpha', 'beta', 'gamma', 'delta', 'epsilon', 'zeta', 'eta', 'theta'];
  state.factories = names.map(name => ({ ...repo(name, '2026-01-01', 0), folders: [] }));
  state.relations = [];
  state.hydrating = true;
  buildWorld(state, state.layoutCache);

  state.factories = names.map(name => ({
    ...repo(name, '2026-01-01', 24000),
    folders: ['src', 'tests', 'docs', 'web', 'cli'].map(f => ({ name: f, loc: 4800, files: 12 })),
  }));
  state.relations = [
    { from: 'alpha', to: 'beta', weight: 20, grade: 2 },
    { from: 'beta', to: 'gamma', weight: 18, grade: 2 },
    { from: 'gamma', to: 'delta', weight: 15, grade: 1 },
    { from: 'beta', to: 'epsilon', weight: 12, grade: 1 },
    { from: 'epsilon', to: 'zeta', weight: 10, grade: 1 },
    { from: 'delta', to: 'eta', weight: 8, grade: 0 },
    { from: 'eta', to: 'theta', weight: 6, grade: 0 },
  ];
  state.expeditions = [
    { run: 'r1', title: 'Run 1', started: '2026-12-08T10:00:00Z' },
    { run: 'r2', title: 'Run 2', started: '2026-12-08T10:01:00Z' },
    { run: 'r3', title: 'Run 3', started: '2026-12-08T10:02:00Z' },
  ];
  state.hydrating = false;
  const world = buildWorld(state, state.layoutCache);
  const cold = buildWorld(state, createLayoutCache());
  const centers = (w: typeof world) => w.compounds.map(c => [c.townId, c.cx, c.cy]);
  assert.deepEqual(centers(world), centers(cold), 'the map after hydration matches a cold load of the same snapshot');

  // Zero crossing on-ground highways.
  const onGround = world.repoRoads.filter(r => r.onGround);
  const ccw = (p: number[], q: number[], r: number[]) => (r[1] - p[1]) * (q[0] - p[0]) > (q[1] - p[1]) * (r[0] - p[0]);
  const cross = (a: number[], b: number[], c: number[], d: number[]) => ccw(a, c, d) !== ccw(b, c, d) && ccw(a, b, c) !== ccw(a, b, d);
  for (let i = 0; i < onGround.length; i++) {
    for (let j = i + 1; j < onGround.length; j++) {
      const r1 = onGround[i], r2 = onGround[j];
      if (r1.fromTownId === r2.fromTownId || r1.fromTownId === r2.toTownId || r1.toTownId === r2.fromTownId || r1.toTownId === r2.toTownId) continue;
      for (let p = 1; p < r1.pts.length; p++) {
        for (let q = 1; q < r2.pts.length; q++) {
          assert.equal(cross(r1.pts[p - 1], r1.pts[p], r2.pts[q - 1], r2.pts[q]), false,
            `crossing roads: ${r1.id} x ${r2.id}`);
        }
      }
    }
  }
});

test('saved history can be scrubbed immediately and stays on the selected date through refresh', t => {
  t.mock.timers.enable({ apis: ['Date', 'setInterval'] });
  let push: PushHandlers;
  const state = testState();
  const transport = { subscribePush(handlers: PushHandlers) { push = handlers; return () => {}; } } as WorldTransport;
  const loaded: WorldSnapshot[] = [];
  const framed: boolean[] = [];
  const controller = createSnapshotController(transport, state, {
    onStatusLoaded: (data, first) => { loaded.push(data); framed.push(first); }, onCapabilities() {},
    onOffline: () => assert.fail(), closeInspect: () => assert.fail(), rebuildWorld() {},
  });
  const saved = { ...snapshot([repo('one'), repo('two')], false), cached: true };
  controller.start(saved);
  assert.ok(timelineSpan(state));
  state.tlLive = false;
  state.tlFrac = .5;
  const selected = replayEpoch(state);
  assert.ok(selected);
  push!.onStatus!({ ...snapshot([], false), loading: true });
  assert.deepEqual(loaded, [saved]);
  const run = { run: 'fresh-run', title: 'Build', attachedTo: 'one', started: '2026-12-07' };
  push!.onStatus!({ ...snapshot([repo('one')]), expeditions: [run], expeditionTimeline: [run] });
  assert.deepEqual(state.expeditions, [run]);
  assert.deepEqual(state.expeditionTimeline, [run]);
  assert.equal(state.factories.length, 2);
  assert.equal(state.startupPreview, true);
  assert.equal(replayEpoch(state), selected);
  state.tlScrubbing = true;
  push!.onStatus!(snapshot([repo('one')], false));
  t.mock.timers.tick(500);
  state.tlScrubbing = false;
  state.lastMapInputMs = Date.now();
  push!.onStatus!(snapshot([repo('one', '2020-01-01'), repo('two'), repo('three')], false));
  t.mock.timers.tick(150);
  state.lastMapInputMs = Date.now();
  t.mock.timers.tick(100);
  assert.equal(loaded.length, 2, 'a refresh interrupted the scrub or the pan immediately following it');
  t.mock.timers.tick(500);
  assert.equal(replayEpoch(state), selected);
  assert.equal(state.factories.length, 3);
  assert.equal(state.startupPreview, false);
  assert.deepEqual(framed, [true, false, true], 'live data replacing a saved map frames the camera like a first load');
  state.lastMapInputMs = Date.now();
  push!.onStatus!(snapshot([repo('one')], false));
  t.mock.timers.tick(220);
  push!.onStatus!(snapshot([repo('one'), repo('two'), repo('three')], false));
  t.mock.timers.tick(500);
  assert.equal(state.factories.length, 3, 'a delayed refresh must not overwrite newer data');
  assert.equal(framed.at(-1), false);
  push!.onStatus!({ ...snapshot([], false), loading: true });
  assert.equal(state.factories.length, 3, 'a restarting server must not blank the live map');
  push!.onStatus!(snapshot([repo('one')], true));
  assert.equal(state.factories.length, 3, 'partial hydration keeps the live towns until discovery completes');
});

test('script holds nest, retain the newest status, and respect export ownership', t => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  let push: PushHandlers;
  const state = testState();
  const transport = { subscribePush(handlers: PushHandlers) { push = handlers; return () => {}; } } as WorldTransport;
  const controller = createSnapshotController(transport, state, {
    onStatusLoaded() {}, onCapabilities() {},
    onOffline: () => assert.fail(), closeInspect() {}, rebuildWorld() {},
  });
  const stop = controller.start();
  push!.onStatus!(snapshot([repo('one')], false));
  const release = controller.holdLive(), releaseInner = controller.holdLive();
  push!.onStatus!(snapshot([repo('two')], false));
  push!.onStatus!(snapshot([repo('three')], false));
  t.mock.timers.tick(2000);
  assert.equal(state.recProgress, null, 'holding live data does not impersonate recording');
  assert.equal(state.factories[0].factory, 'one');
  releaseInner(); releaseInner();
  assert.equal(state.factories[0].factory, 'one', 'another holder still owns the snapshot');
  state.recProgress = 0;
  release();
  assert.equal(state.factories[0].factory, 'one', 'export still owns the snapshot');
  state.recProgress = null;
  t.mock.timers.tick(500);
  assert.equal(state.factories[0].factory, 'three');
  const lastRelease = controller.holdLive();
  push!.onStatus!(snapshot([repo('four')], false));
  lastRelease();
  assert.equal(state.factories[0].factory, 'four', 'release applies waiting data synchronously');
  const abandoned = controller.holdLive();
  push!.onStatus!(snapshot([repo('five')], false));
  stop?.(); abandoned(); t.mock.timers.tick(2000);
  assert.equal(state.factories[0].factory, 'four', 'disposal discards pending data');
});
