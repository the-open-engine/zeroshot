import assert from 'node:assert/strict';
import test from 'node:test';
import { buildDistrictSubBuildings } from '../src/archetypes.js';
import type { Bounds } from '../src/camera.js';
import { everythingOn } from '../src/director.js';
import {
  composeRevealWithDrillDown,
  selectDrillDownTarget,
} from '../src/drill-down.js';
import { buildWorld } from '../src/layout/world.js';
import { planClip } from '../src/replay-plan.js';
import { prepareRevealDrillDown } from '../src/render-runner.js';
import { reveal, stagePose } from '../src/reveal.js';
import { shortenSiblingLabels } from '../src/village-layouts/overview-labels.js';
import { SnapshotTransport } from '../src/snapshot-transport.js';
import { StaticVillageStore } from '../src/static-village.js';
import { EmbeddedTransport } from '../src/transport.js';
import { VillageStore } from '../src/village-store.js';
import type { VillagePage, VillageSnapshot, VillageTile, Ward } from '../src/village-types.js';
import type { WorldTransport } from '../src/types.js';
import { testState } from './state-fixture.js';

function makeWard(id: number, path: string, loc: number, count: number): Ward {
  return { id, path, at: [0, 0], r: 2, hull: [], count, alive: count, loc, spans: [[0, -1]], landmarks: [] };
}

function makeLot(path: string, loc: number) {
  return { path, at: [0, 0] as [number, number], door: [0, 0] as [number, number], loc, states: [[0, 3]] as [number, number][] };
}

test('large multi-level districts build up to 14 varied module buildings that scale vertically with LOC', () => {
  const children = Array.from({ length: 14 }, (_, i) => ({
    name: `mod${i}`,
    path: `crates/mod${i}`,
    loc: 28_000 - i * 1_500,
    files: 24,
    stack: 'systems',
  }));
  const built = buildDistrictSubBuildings({
    name: 'crates',
    px: 0,
    py: 0,
    loc: children.reduce((sum, c) => sum + c.loc, 0),
    fresh: false,
    folderStack: 'systems',
    children,
  });
  assert.equal(built.subs.length, 14);
  assert.ok(built.subs[0].stories >= 3, 'a 28k LOC main module reaches 3-storey stature');
  assert.ok(built.subs[0].tall > built.subs[13].tall, 'larger modules stand visibly taller than smaller ones');
});

test('selectDrillDownTarget chooses a multi-level building and verifies both cutaway and inner room open', () => {
  const state = testState();
  state.factories = [{
    factory: 'big-repo',
    kind: 'repo',
    settlement: { head: 'public', totalCommits: 100, totalLoc: 150_000 },
    folders: [
      {
        name: 'crates',
        loc: 110_000,
        files: 90,
        children: [
          { name: 'engine', path: 'crates/engine', loc: 70_000, files: 50 },
          { name: 'cli', path: 'crates/cli', loc: 40_000, files: 40 },
        ],
      },
      { name: 'docs', loc: 5_000, files: 10, children: [] },
    ],
  }];
  const [comp] = buildWorld(state).compounds;

  const root = makeWard(0, '', 115_000, 100);
  const cratesW = makeWard(1, 'crates', 110_000, 90);
  const docsW = makeWard(2, 'docs', 5_000, 10);
  const engineW = makeWard(3, 'crates/engine', 70_000, 50);
  const cliW = makeWard(4, 'crates/cli', 40_000, 40);
  const plannerW = makeWard(5, 'crates/engine/planner', 45_000, 30);
  const runnerW = makeWard(6, 'crates/engine/runner', 25_000, 20);

  const tiles = new Map<number, VillageTile>([
    [0, { wards: [cratesW, docsW], lots: [], streets: [] }],
    [1, { wards: [engineW, cliW], lots: [], streets: [] }],
    [2, { wards: [], lots: [makeLot('docs/readme.md', 500)], streets: [] }],
    [3, { wards: [plannerW, runnerW], lots: [], streets: [] }],
    [4, { wards: [], lots: [makeLot('crates/cli/main.rs', 4000)], streets: [] }],
    [5, { wards: [], lots: [makeLot('crates/engine/planner/graph.rs', 18000), makeLot('crates/engine/planner/dag.rs', 14000)], streets: [] }],
    [6, { wards: [], lots: [makeLot('crates/engine/runner/exec.rs', 12000)], streets: [] }],
  ]);
  const snap: VillageSnapshot = { root, tiles, opacity: () => 1 };
  const target = selectDrillDownTarget(comp, snap, { w: 1080, h: 1080 });
  assert.ok(target, 'expected a drill-down target');
  assert.equal(target.buildingPath, 'crates/engine');
  assert.equal(target.roomPath, 'crates/engine/planner');
  assert.ok(target.buildingPose.scale >= 2.6, 'building zoom opens cutaway');
  assert.ok(target.roomPose && target.roomPose.scale > target.buildingPose.scale, 'room zoom pushes deeper than building zoom');
});

test('composeRevealWithDrillDown preserves growth framing, dives through building and room, and returns to overview for closing hold', () => {
  const a: Bounds = { x1: -5, y1: -5, x2: 5, y2: 5, topZ: 120 };
  const b: Bounds = { x1: -12, y1: -12, x2: 12, y2: 12, topZ: 160 };
  const stage = (box: Bounds) => ({ repositories: new Map([['t1', box]]), all: everythingOn(new Map([['t1', box]])) });
  const viewport = { w: 1080, h: 1080 };
  const base = reveal([stage(a), stage(b), stage(b), stage(b), stage(b)], viewport, 0.5);
  const overview = base.camera(4);
  const buildingPose = { x: 200, y: 200, scale: 4.5 };
  const roomPose = { x: -100, y: -100, scale: 12.0 };
  const composed = composeRevealWithDrillDown(
    base,
    { townId: 't1', buildingPath: 'crates/engine', buildingPose, roomPath: 'crates/engine/planner', roomPose },
    { viewport, growthShare: 0.5, movingShare: 0.85 },
  );
  // Growth phase matches base reveal identically.
  assert.deepEqual(composed.camera(0), base.camera(0));
  assert.deepEqual(composed.camera(2), base.camera(2));
  // Peak of room hold hits roomPose scale.
  const midRoomShot = (0.5 + (0.85 - 0.5) * 0.70) * 4;
  assert.equal(composed.camera(midRoomShot).scale, roomPose.scale);
  // Closing hold returns cleanly to full overview.
  assert.deepEqual(composed.camera(4), overview);
  assert.deepEqual(composed.camera(0.85 * 4), overview);
});

test('StaticVillageStore and EmbeddedTransport serve drill-down tiles locally without a backend', async () => {
  const root = makeWard(0, '', 10_000, 10);
  const srcW = makeWard(1, 'src', 10_000, 10);
  const atlas: VillagePage = {
    grouping: 'folders',
    version: 'public',
    root,
    tiles: {
      '0': { wards: [srcW], lots: [], streets: [] },
      '1': { wards: [], lots: [makeLot('src/index.ts', 500)], streets: [] },
    },
  };
  const store = new StaticVillageStore();
  assert.equal(store.registerMap({ 'org/app': atlas }), true);
  const rootPage = store.fetch('app', undefined, [], [], { repoId: 'org/app' });
  assert.equal(rootPage?.version, 'public');
  assert.ok(rootPage?.tiles['0'] && rootPage?.tiles['1']);

  const listeners: ((event: MessageEvent) => void)[] = [];
  const posted: unknown[] = [];
  const fakeParent = { postMessage: (msg: unknown) => { posted.push(msg); } };
  const fakeHost = {
    parent: fakeParent as unknown as Window,
    addEventListener: (_type: string, fn: (event: MessageEvent) => void) => { listeners.push(fn); },
    removeEventListener: (_type: string, fn: (event: MessageEvent) => void) => {
      const idx = listeners.indexOf(fn);
      if (idx >= 0) listeners.splice(idx, 1);
    },
  };
  const transport = new EmbeddedTransport(fakeHost as unknown as Window, 'https://zeroshot.sh');
  let villageCap = false;
  transport.subscribePush({ onCapabilities: caps => { villageCap = Boolean(caps.village); } });
  const dispatch = (data: unknown) => {
    for (const fn of listeners) fn({ source: fakeParent, origin: 'https://zeroshot.sh', data } as unknown as MessageEvent);
  };
  dispatch({ type: 'zeroshot-world:village-atlas', payload: { repo: 'app', repoId: 'org/app', page: atlas } });
  assert.equal(villageCap, true);
  const page = await transport.fetchVillage('app', undefined, [], [], { repoId: 'org/app' });
  assert.equal(page.root?.id, 0);
  assert.equal(posted.filter(m => (m as { type?: string }).type === 'zeroshot-world:village-request').length, 0);
});

test('selectDrillDownTarget respects historical endpoint epoch and skips rooms created after --to', () => {
  const cutoff = Date.parse('2026-06-01T00:00:00Z');
  const later = Date.parse('2026-09-01T00:00:00Z');
  const state = testState();
  state.factories = [{
    factory: 'hist-repo',
    kind: 'repo',
    settlement: { head: 'public', totalCommits: 50, totalLoc: 80_000 },
    folders: [{
      name: 'crates',
      loc: 80_000,
      files: 40,
      children: [
        { name: 'engine', path: 'crates/engine', loc: 60_000, files: 30 },
        { name: 'cli', path: 'crates/cli', loc: 20_000, files: 10 },
      ],
    }],
  }];
  const [comp] = buildWorld(state, null, cutoff).compounds;
  const histComp = { ...comp, epochMs: cutoff };

  const root = makeWard(0, '', 80_000, 40);
  const cratesW = makeWard(1, 'crates', 80_000, 40);
  const engineW = makeWard(2, 'crates/engine', 60_000, 30);
  const oldRoom: Ward = { ...makeWard(3, 'crates/engine/core', 20_000, 10), spans: [[Date.parse('2026-01-01T00:00:00Z'), -1]] };
  const futureRoom: Ward = { ...makeWard(4, 'crates/engine/future', 90_000, 30), spans: [[later, -1]] };
  const tiles = new Map<number, VillageTile>([
    [0, { wards: [cratesW], lots: [], streets: [] }],
    [1, { wards: [engineW], lots: [], streets: [] }],
    [2, { wards: [oldRoom, futureRoom], lots: [], streets: [] }],
    [3, { wards: [], lots: [{ ...makeLot('crates/engine/core/lib.rs', 5_000), states: [[Date.parse('2026-02-01T00:00:00Z'), 3]] }], streets: [] }],
    [4, { wards: [], lots: [{ ...makeLot('crates/engine/future/big.rs', 50_000), states: [[later, 5]] }], streets: [] }],
  ]);
  const target = selectDrillDownTarget(histComp, { root, tiles, opacity: () => 1 }, { w: 1080, h: 1080 });
  assert.ok(target);
  assert.equal(target.roomPath, 'crates/engine/core', 'must choose the room present at --to, not the larger future room');
});

test('SnapshotTransport enables village drill-down when a static snapshot includes inline villages', async () => {
  const root = makeWard(0, '', 10_000, 10);
  const srcW = makeWard(1, 'src', 10_000, 10);
  const atlas: VillagePage = {
    grouping: 'folders',
    version: 'public',
    root,
    tiles: {
      '0': { wards: [srcW], lots: [], streets: [] },
      '1': { wards: [], lots: [makeLot('src/app.ts', 500)], streets: [] },
    },
  };
  const payload = {
    schemaVersion: 1,
    factories: [{ factory: 'demo', repoId: 'org/demo', settlement: { head: 'public', totalLoc: 10_000 } }],
    villages: { 'org/demo': atlas },
  };
  const fakeFetch = async () => ({ ok: true, status: 200, json: async () => payload }) as unknown as Response;
  const transport = new SnapshotTransport('./world.json', fakeFetch, 'https://zeroshot.sh/world/');
  const status = await transport.fetchStatus();
  assert.equal(transport.capabilities.village, true);
  assert.equal(status.host?.village, true);
  const page = await transport.fetchVillage('demo', undefined, [], [], { repoId: 'org/demo' });
  assert.equal(page.version, 'public');
  assert.ok(page.tiles['1']);
});

test('planClip does not shorten history replay when followAction is false', () => {
  const state = testState();
  state.followAction = false;
  state.factories = [{
    factory: 'alpha',
    kind: 'repo',
    settlement: {
      totalCommits: 40,
      totalLoc: 20_000,
      timeline: [
        { at: '2026-01-01T00:00:00Z', total: 1 },
        { at: '2026-06-01T00:00:00Z', total: 40 },
      ],
    },
  }];
  const plan = planClip(
    { state, actions: { rebuildWorld() {} } },
    450,
    { w: 1080, h: 1080 },
    false,
    {
      fps: 30,
      endHoldS: 2,
      pace: 'linear',
      reveal: true,
      drillDown: { townId: 'alpha', buildingPath: 'src', buildingPose: { x: 0, y: 0, scale: 4 } },
    },
  );
  // Without followAction, growth spans all 390 moving frames (at frame 300 it is still advancing, not stalled at 1.0).
  assert.ok(plan.frac(300) < 0.9, `expected growth still advancing at frame 300, got ${plan.frac(300)}`);
  assert.equal(plan.shots, undefined);
});

test('VillageStore detects temporary head-only atlases until file history arrives', async () => {
  const root = makeWard(0, '', 5_000, 5);
  let served: VillagePage = {
    grouping: 'folders',
    version: 'abc123-head-0001',
    root,
    tiles: { '0': { wards: [], lots: [{ ...makeLot('src/a.ts', 100), states: [[0, 2]] }], streets: [] } },
  };
  const transport = {
    capabilities: { village: true, localActions: false, recording: false },
    fetchVillage: async () => served,
  } as unknown as WorldTransport;
  const store = new VillageStore(transport, () => {});
  store.ensure('demo');
  await new Promise(r => setTimeout(r, 10));
  assert.equal(store.isTemporaryHead('demo'), true);
  served = {
    grouping: 'folders',
    version: 'abc123-0002',
    root,
    tiles: { '0': { wards: [], lots: [{ ...makeLot('src/a.ts', 100), states: [[Date.parse('2026-01-01T00:00:00Z'), 2]] }], streets: [] } },
  };
  await (store as unknown as { streamOf(r: string): { refresh(): Promise<void> } }).streamOf('demo').refresh();
  assert.equal(store.isTemporaryHead('demo'), false);
});

test('EmbeddedTransport refreshes already-loaded VillageStore rooms on replacement village-atlas messages', async () => {
  const listeners = new Set<(event: MessageEvent) => void>();
  const parent = { postMessage() {} };
  const fakeWindow = {
    parent,
    addEventListener(_type: string, fn: (event: MessageEvent) => void) { listeners.add(fn); },
    removeEventListener(_type: string, fn: (event: MessageEvent) => void) { listeners.delete(fn); },
  } as unknown as Pick<Window, 'parent' | 'addEventListener' | 'removeEventListener'>;

  const transport = new EmbeddedTransport(fakeWindow, 'https://zeroshot.sh');
  let redraws = 0;
  let atlasEvents = 0;
  const store = new VillageStore(transport, () => { redraws++; });
  const unsub = transport.subscribePush({
    onVillageAtlas() {
      atlasEvents++;
      store.refreshLoaded(true);
    },
  });

  const emitAtlas = (page: VillagePage) => {
    for (const fn of listeners) {
      fn({
        source: parent,
        origin: 'https://zeroshot.sh',
        data: { type: 'zeroshot-world:village-atlas', payload: { repo: 'demo', repoId: 'org/demo', page } },
      } as unknown as MessageEvent);
    }
  };

  const oldRoot = makeWard(0, '', 5_000, 2);
  const oldRoom = makeWard(1, 'old-room', 5_000, 2);
  emitAtlas({
    grouping: 'folders',
    version: 'public',
    root: oldRoot,
    tiles: {
      '0': { wards: [oldRoom], lots: [], streets: [] },
      '1': { wards: [], lots: [makeLot('old-room/a.ts', 400)], streets: [] },
    },
  });
  store.ensure({ factory: 'demo', repoId: 'org/demo' });
  await new Promise(r => setTimeout(r, 15));
  assert.equal(store.snapshot({ factory: 'demo', repoId: 'org/demo' }, 0, true)?.tiles.get(0)?.wards[0]?.path, 'old-room');

  const newRoot = makeWard(0, '', 8_000, 4);
  const newRoom = makeWard(2, 'new-room', 8_000, 4);
  emitAtlas({
    grouping: 'folders',
    version: 'public',
    root: newRoot,
    tiles: {
      '0': { wards: [newRoom], lots: [], streets: [] },
      '2': { wards: [], lots: [makeLot('new-room/b.ts', 900)], streets: [] },
    },
  });
  await new Promise(r => setTimeout(r, 15));
  const updated = store.snapshot({ factory: 'demo', repoId: 'org/demo' }, 0, true);
  assert.equal(atlasEvents, 2);
  assert.ok(redraws >= 2);
  assert.equal(updated?.tiles.get(0)?.wards[0]?.path, 'new-room');
  assert.equal(updated?.tiles.has(1), false, 'stale tile from previous atlas must be cleared');
  assert.ok(updated?.tiles.has(2), 'replacement room tile must be installed');
  unsub();
  store.dispose();
});

test('prepareRevealDrillDown waits for history-backed atlas before choosing target', async () => {
  const root = makeWard(0, '', 30_000, 12);
  const core = makeWard(1, 'core', 30_000, 12);
  const tempRoom = makeWard(2, 'core/temp', 10_000, 4);
  const realRoom = makeWard(3, 'core/engine', 25_000, 10);
  const born = Date.parse('2026-01-15T00:00:00Z');
  let rootFetches = 0;

  const transport = {
    capabilities: { village: true, localActions: false, recording: true },
    fetchVillage: async (_repo: string, version?: string, tiles: number[] = []) => {
      if (!version) {
        rootFetches++;
        if (rootFetches === 1) {
          return {
            grouping: 'folders',
            version: 'abc123-head-0001',
            root,
            tiles: { '0': { wards: [core], lots: [], streets: [] } },
          } as VillagePage;
        }
        return {
          grouping: 'folders',
          version: 'abc123-0002',
          root,
          tiles: { '0': { wards: [core], lots: [], streets: [] } },
        } as VillagePage;
      }
      const out: Record<string, VillageTile> = {};
      if (version.includes('-head-')) {
        if (tiles.includes(1)) out['1'] = { wards: [tempRoom], lots: [], streets: [] };
        if (tiles.includes(2)) out['2'] = { wards: [], lots: [{ ...makeLot('core/temp/a.ts', 100), states: [[0, 2]] }], streets: [] };
      } else {
        if (tiles.includes(1)) out['1'] = { wards: [realRoom], lots: [], streets: [] };
        if (tiles.includes(3)) out['3'] = { wards: [], lots: [{ ...makeLot('core/engine/main.rs', 800), states: [[born, 4]] }], streets: [] };
      }
      return { grouping: 'folders', tiles: out, locations: {} } as VillagePage;
    },
  } as unknown as WorldTransport;

  const state = testState();
  state.factories = [{
    factory: 'demo',
    kind: 'repo',
    settlement: {
      head: 'abc123',
      totalCommits: 40,
      totalLoc: 30_000,
    },
    folders: [{ name: 'core', loc: 30_000, files: 12, children: [{ name: 'engine', path: 'core/engine', loc: 25_000, files: 10 }] }],
  }];
  const village = new VillageStore(transport, () => {});
  const app = {
    state,
    village,
    rebuildWorld() {
      state.world = buildWorld(state);
    },
  } as unknown as Parameters<typeof prepareRevealDrillDown>[0];

  const target = await prepareRevealDrillDown(
    app,
    {
      camera: 'reveal',
      followAction: true,
      reducedMotion: false,
      format: 'mp4',
      durationS: 15,
      fps: 30,
      endHoldS: 2,
    } as Parameters<typeof prepareRevealDrillDown>[1],
    { w: 1080, h: 1080 },
    3_000,
  );
  assert.ok(rootFetches >= 2, 'should refresh root until history-backed atlas replaces temporary head');
  assert.equal(village.isTemporaryHead(state.factories[0]), false);
  assert.ok(target, 'should select a drill-down target from the history-backed atlas');
  assert.equal(target?.buildingPath, 'core');
  assert.equal(target?.roomPath, 'core/engine');
  village.dispose();
});

test('VillageStore.refreshLoaded(true) queues a follow-up refresh while a village request is in flight', async () => {
  const oldRoot = makeWard(0, '', 5_000, 2);
  const oldRoom = makeWard(1, 'old-room', 5_000, 2);
  const newRoot = makeWard(0, '', 8_000, 4);
  const newRoom = makeWard(2, 'fresh-room', 8_000, 4);
  let releaseFirst!: () => void;
  let calls = 0;

  const transport = {
    capabilities: { village: true, localActions: false, recording: false },
    fetchVillage: async () => {
      calls++;
      if (calls === 1) {
        await new Promise<void>(resolve => { releaseFirst = resolve; });
        return {
          grouping: 'folders',
          version: 'public',
          root: oldRoot,
          tiles: { '0': { wards: [oldRoom], lots: [], streets: [] }, '1': { wards: [], lots: [makeLot('old-room/a.ts', 200)], streets: [] } },
        } as VillagePage;
      }
      return {
        grouping: 'folders',
        version: 'public#1',
        root: newRoot,
        tiles: { '0': { wards: [newRoom], lots: [], streets: [] }, '2': { wards: [], lots: [makeLot('fresh-room/b.ts', 600)], streets: [] } },
      } as VillagePage;
    },
  } as unknown as WorldTransport;

  const store = new VillageStore(transport, () => {});
  store.ensure('demo');
  // Replacement atlas arrives before the initial request finishes.
  store.refreshLoaded(true);
  releaseFirst();
  await new Promise(r => setTimeout(r, 20));
  const snap = store.snapshot('demo', 0, true);
  assert.equal(calls, 2);
  assert.equal(snap?.tiles.get(0)?.wards[0]?.path, 'fresh-room');
  assert.equal(snap?.tiles.has(1), false);
  assert.ok(snap?.tiles.has(2));
  store.dispose();
});

test('shortenSiblingLabels strips shared separator prefixes without creating collisions', () => {
  const shortened = shortenSiblingLabels([
    'native_v2_admission',
    'native_v2_delivery',
    'native_v2_files',
    'harnesses',
    'source_code',
  ]);
  assert.equal(shortened.get('native_v2_admission'), 'admission');
  assert.equal(shortened.get('native_v2_delivery'), 'delivery');
  assert.equal(shortened.get('native_v2_files'), 'files');
  assert.equal(shortened.get('harnesses'), 'harnesses');
  assert.equal(shortened.get('source_code'), 'source_code');

  const crates = shortenSiblingLabels([
    'openengine-cluster-client/tests',
    'openengine-cluster-server/tests',
    'websocket',
  ]);
  assert.equal(crates.get('openengine-cluster-client/tests'), 'client/tests');
  assert.equal(crates.get('openengine-cluster-server/tests'), 'server/tests');
  assert.equal(crates.get('websocket'), 'websocket');

  // Collision guard: never collapse a prefixed sibling onto an existing unprefixed sibling.
  const colliding = shortenSiblingLabels(['core_api', 'core_cli', 'api']);
  assert.equal(colliding.get('core_api'), 'core_api');
  assert.equal(colliding.get('api'), 'api');
  assert.equal(colliding.get('core_cli'), 'cli');

  // Transitive fallback guard: restoring a colliding original name must also revert any
  // other shortened caption that now matches that restored original name.
  const transitive = shortenSiblingLabels([
    'foo_bar_api', 'foo_xyz', 'bar_api', 'bar_cli', 'baz_api', 'baz_xyz',
  ]);
  assert.equal(new Set(transitive.values()).size, 6, 'all resulting captions must remain unique');
  assert.equal(transitive.get('foo_bar_api'), 'foo_bar_api');
  assert.equal(transitive.get('bar_api'), 'bar_api');
});

test('reveal with reframe eases back in after a permanent deletion without clipping while alive', () => {
  const town: Bounds = { x1: -4, y1: -4, x2: 4, y2: 4, topZ: 110 };
  const outlier: Bounds = { x1: 18, y1: -24, x2: 22, y2: -14, topZ: 210 };
  const makeStage = (...boxes: Bounds[]) => {
    const repositories = new Map(boxes.map((b, i) => [String(i), b]));
    return { repositories, all: everythingOn(repositories) };
  };
  const stages = Array.from({ length: 42 }, (_, i) => (i >= 10 && i <= 18 ? makeStage(town, outlier) : makeStage(town)));
  const view = { w: 1080, h: 1080 };
  const path = reveal(stages, view, 0.85, { reframe: true });
  // While the outlier is alive at shot 18, framing stays wide enough for it.
  const wideScale = path.camera(18).scale;
  // Once permanently deleted, framing settles smoothly back in to match the surviving town.
  const settledScale = path.camera(35).scale;
  const targetScale = stagePose(stages[stages.length - 1], view).scale;
  assert.ok(settledScale > wideScale * 1.25, `expected settle-in (${settledScale}) > wide (${wideScale})`);
  assert.ok(Math.abs(settledScale - targetScale) < 1e-6);

  // Late deletion near `stop`: shrink must never begin before stage 50 while the outlier is still alive.
  const lateStages = Array.from({ length: 61 }, (_, i) => (i >= 10 && i <= 49 ? makeStage(town, outlier) : makeStage(town)));
  const late = reveal(lateStages, view, 0.87, { reframe: true });
  const at20 = late.camera(20).scale;
  assert.equal(late.camera(45).scale, at20, 'must not start zooming in before stage 50');
  assert.equal(late.camera(49).scale, at20, 'must still frame outlier through stage 49');
  assert.ok(late.camera(53).scale > at20 * 1.25, 'should settle to surviving town by stop');
});
