import assert from 'node:assert/strict';
import test from 'node:test';
import type { Bounds } from '../src/camera.js';
import { everythingOn } from '../src/director.js';
import {
  composeRevealWithDrillDown,
  selectDrillDownTarget,
} from '../src/drill-down.js';
import { buildWorld } from '../src/layout/world.js';
import { townMaturity } from '../src/math.js';
import { reveal } from '../src/reveal.js';
import { StaticVillageStore } from '../src/static-village.js';
import { EmbeddedTransport } from '../src/transport.js';
import type { VillagePage, VillageSnapshot, VillageTile, Ward } from '../src/village-types.js';
import { testState } from './state-fixture.js';

function makeWard(id: number, path: string, loc: number, count: number): Ward {
  return { id, path, at: [0, 0], r: 2, hull: [], count, alive: count, loc, spans: [[0, -1]], landmarks: [] };
}

function makeLot(path: string, loc: number) {
  return { path, at: [0, 0] as [number, number], door: [0, 0] as [number, number], loc, states: [[0, 3]] as [number, number][] };
}

test('townMaturity keeps small villages compact while scaling >100k LOC repos into towered/walled cities', () => {
  assert.ok(townMaturity(50_000) < 0.24, '50k LOC stays compact below plinth threshold');
  assert.ok(townMaturity(100_000) >= 0.42, '100k LOC reaches corner towers');
  assert.ok(townMaturity(250_000) >= 0.78, '250k LOC reaches walled city + keep');
  assert.ok(townMaturity(1_000_000) > townMaturity(400_000), 'monorepos continue growing smoothly');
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
