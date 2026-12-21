import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildCompoundVillageFrame,
  districtZoomMinScale,
  tierAt,
  tileLiveLots,
  tileNamedWards,
  wardPresentAt,
  wardZoomMinScale,
  type Lot,
  type Tiles,
  type Ward,
} from '../src/village-model';
import { areaToCamera, type Camera } from '../src/camera';
import { createHitRegistry, hitAt } from '../src/hit-testing';
import { buildDistrictSubBuildings } from '../src/archetypes';
import { toScreen } from '../src/iso-primitives';
import { registerWorldHits } from '../src/world-hits';
import type { Compound, RenderEnv } from '../src/world-types';

const liveLot: Lot = {
  path: 'crates/core.rs',
  at: [8, 4],
  door: [5, 2],
  loc: 140,
  states: [
    [10, 0],
    [30, 3],
  ],
};

const deletedLot: Lot = {
  path: 'legacy/old.py',
  at: [-6, -4],
  door: [-3, -2],
  loc: 0,
  states: [
    [10, 5],
    [25, -1],
  ],
};

const cratesWard: Ward = {
  id: 2,
  path: 'crates',
  at: [0, 0],
  r: 18,
  count: 1,
  alive: 1,
  loc: 140,
  spans: [[10, -1]],
  hull: [[-12, -10], [14, -10], [14, 10], [-12, 10]],
  landmarks: [liveLot],
};

const legacyWard: Ward = {
  id: 3,
  path: 'legacy',
  at: [24, 0],
  r: 14,
  count: 1,
  alive: 0,
  loc: 0,
  spans: [[10, 25]],
  hull: [[-8, -8], [8, -8], [8, 8], [-8, 8]],
  landmarks: [deletedLot],
};

const rootWard: Ward = {
  id: 1,
  path: '',
  at: [0, 0],
  r: 40,
  count: 2,
  alive: 1,
  loc: 140,
  spans: [[10, -1]],
  hull: [[-20, -20], [36, -20], [36, 20], [-20, 20]],
  landmarks: [liveLot],
};

function makeCompound(agentFile = 'crates/core.rs', epochMs: number | null = null): Compound {
  return {
    townId: '0',
    appearanceSeed: 0,
    cx: 0,
    cy: 0,
    outerR: 3,
    liveOuterR: 3,
    maturity: 0.6,
    archStyle: 'citadel',
    ageDays: 0,
    vitality: 1,
    dormancy: 0,
    ruin: 0,
    peakZ: 60,
    bounds: { x1: -4, y1: -4, x2: 4, y2: 4 },
    f: { factory: 'demo', repoRoot: '/tmp/demo', settlement: { head: 'abc123', totalLoc: 140 } },
    pf: { factory: 'demo', lanes: [] },
    snap: { founded: true, totalLoc: 140, totalCommits: 2, keptChanges: 0, folders: {} },
    districts: [{
      name: 'crates',
      idx: 0,
      x: 2.8,
      y: 0,
      radius: 1.5,
      locAtT: 140,
      commitsAtT: 2,
      filesAtT: 1,
      fresh: false,
      subs: [],
      weight: 0.3,
      masonry: 0.2,
      arch: 'foundry',
      road: [[0, 0], [2.8, 0]],
      roadGrade: 0,
    }],
    approaches: [],
    districtMap: new Map(),
    hotDistricts: new Set(),
    sites: [],
    secondaryScaffolds: [],
    camp: null,
    carts: [],
    barn: null,
    epics: [],
    yardStacks: [],
    yardCrates: [],
    yardExtra: 0,
    exps: [], expeditionCamps: [],
    extWorking: [{
      x: 2.8, y: 0, townId: '0', seed: 1,
      a: { id: 'a1', harness: 'claude', label: 'Claude', title: 'edit', file: agentFile },
    }],
    extBench: null,
    stations: [],
    wildFlora: [],
    rubble: [],
    liveMode: epochMs == null,
    epochMs,
    isWorking: true,
    metaActive: false,
  };
}

const baseCam: Camera = {
  x: 400, y: 300, scale: 0.6, w: 800, h: 600, dpr: 1,
  userMoved: false, targetX: 400, targetY: 300, targetScale: 0.6,
};
/** The zoom a double-click or zoom chip guarantees for the fixture's only district. */
const districtOpenScale = (comp = makeCompound()) => districtZoomMinScale(comp, comp.districts[0]);

test('wardPresentAt hides deleted wards at HEAD and restores them during replay', () => {
  assert.equal(wardPresentAt(cratesWard, Infinity), true);
  assert.equal(wardPresentAt(legacyWard, Infinity), false);
  assert.equal(wardPresentAt(legacyWard, 15), true);
  assert.equal(wardPresentAt(legacyWard, 25), false);
  assert.equal(tierAt(liveLot, 5), -1);
  assert.equal(tierAt(liveLot, 35), 3);
});

test('leaf district unfolds cleanly inside its footprint with active file highlight', () => {
  const tiles: Tiles = new Map([
    [1, { wards: [cratesWard, legacyWard], lots: [], streets: [[[0, 0], [24, 0]]] }],
    [2, { wards: [], lots: [liveLot], streets: [[[0, 0], [5, 2]]] }],
  ]);
  const snap = { root: rootWard, tiles, opacity: () => 1 };
  const view = { x0: -1000, y0: -1000, x1: 1000, y1: 1000 };
  const farFrame = buildCompoundVillageFrame(makeCompound(), snap, view, baseCam, false);
  assert.equal(farFrame.districtUnfold.size, 0);
  assert.equal(farFrame.nodes.length, 0);

  const town = makeCompound();
  town.districts[0].radius = 3;
  const townView = buildCompoundVillageFrame(town, snap, view, { ...baseCam, scale: 1.48 }, true);
  assert.equal(townView.districtUnfold.size, 0, 'selecting a town keeps its workshop roofs visible');

  const camNear: Camera = { ...baseCam, scale: districtOpenScale(), targetScale: districtOpenScale() };
  const nearFrame = buildCompoundVillageFrame(makeCompound(), snap, view, camNear, true);
  assert.equal(nearFrame.districtUnfold.get('crates'), 1);
  assert.equal(nearFrame.nodes.length, 1);
  const node = nearFrame.nodes[0];
  assert.equal(node.kind, 'file');
  assert.equal(node.path, 'crates/core.rs');
  assert.equal(node.hot, true);
  assert.deepEqual(node.agents, ['Claude']);
  assert.ok(Math.hypot(node.wx - 2.8, node.wy) <= 1.85);
});

test('a lone building keeps its roof until the building, not its plot, is large on screen', () => {
  const tiles: Tiles = new Map([
    [1, { wards: [cratesWard], lots: [], streets: [] }],
    [2, { wards: [], lots: [liveLot], streets: [] }],
  ]);
  const snap = { root: rootWard, tiles, opacity: () => 1 };
  const view = { x0: -1000, y0: -1000, x1: 1000, y1: 1000 };
  const comp = makeCompound();
  const d = comp.districts[0];
  d.radius = 3;
  d.subs = [{ x: d.x, y: d.y, rx: 0.42, ry: 0.4, tall: 20, roofH: 8, roofStyle: 'gableX', shape: 'box', chimney: false, arch: 'foundry', tier: 1, townStyle: 'citadel', seed: 1, stories: 1, masonry: 0.6, fresh: false, roof: '#8e5242', isMain: true, peakZ: 30, module: { path: 'crates', label: 'crates', loc: 140 } }];
  // The plot is past every open threshold here, whereas the building is about 125 px wide.
  const plotWide = buildCompoundVillageFrame(comp, snap, view, { ...baseCam, scale: 2.4 }, true);
  assert.equal(plotWide.districtUnfold.size, 0, 'a small building keeps its roof while only its plot is large');
  const zoomed = buildCompoundVillageFrame(comp, snap, view, { ...baseCam, scale: districtZoomMinScale(comp, d) }, true);
  assert.equal(zoomed.districtUnfold.get('crates'), 1, 'zooming to the folder still opens it fully');
});

test('multi-module district unwraps dominant src/ wrapper into non-overlapping quarters with active-file beacons', () => {
  const mkWard = (id: number, path: string, alive: number, loc: number): Ward => ({
    id, path, at: [0, 0], r: 10, count: alive, alive, loc, spans: [[10, -1]], hull: [], landmarks: [],
  });
  const srcWard = mkWard(10, 'crates/src', 30, 6000);
  const agentsWard = mkWard(11, 'crates/src/agents', 12, 2600);
  const repoWard = mkWard(12, 'crates/src/repo', 10, 2100);
  const worldWard = mkWard(13, 'crates/src/world', 8, 1300);
  const tiles: Tiles = new Map([
    [1, { wards: [cratesWard], lots: [], streets: [] }],
    [2, { wards: [srcWard], lots: [], streets: [] }],
    [10, { wards: [agentsWard, repoWard, worldWard], lots: [], streets: [] }],
  ]);
  const snap = { root: rootWard, tiles, opacity: () => 1 };
  const view = { x0: -1000, y0: -1000, x1: 1000, y1: 1000 };
  const camNear: Camera = { ...baseCam, scale: districtOpenScale(), targetScale: districtOpenScale() };
  const frame = buildCompoundVillageFrame(makeCompound('crates/src/agents/mod.rs'), snap, view, camNear, true);

  const labels = frame.nodes.map(n => n.label).sort();
  assert.deepEqual(labels, ['agents/', 'repo/', 'world/']);

  const hotNode = frame.nodes.find(n => n.label === 'agents/');
  assert.ok(hotNode?.hot);
  assert.deepEqual(hotNode.activeFiles, ['crates/src/agents/mod.rs']);

  // Every pair of sibling quarters must remain strictly non-overlapping.
  for (let i = 0; i < frame.nodes.length; i++) {
    for (let j = i + 1; j < frame.nodes.length; j++) {
      const a = frame.nodes[i];
      const b = frame.nodes[j];
      const dist = Math.hypot(a.wx - b.wx, a.wy - b.wy);
      assert.ok(dist >= a.worldR + b.worldR - 1e-6, `${a.label} overlaps ${b.label}: ${dist} < ${a.worldR + b.worldR}`);
    }
  }
});

test('self-path bucket wards stay loose files and never create duplicate sub-module quarters', () => {
  const mkWard = (id: number, path: string, alive: number, loc: number): Ward => ({
    id, path, at: [0, 0], r: 10, count: alive, alive, loc, spans: [[10, -1]], hull: [], landmarks: [],
  });
  const looseLot: Lot = { path: 'crates/src/app.rs', at: [0, 0], door: [0, 0], loc: 180, states: [[10, 3]] };
  const bucket1 = mkWard(20, 'crates/src', 5, 600);
  const bucket2 = mkWard(21, 'crates/src', 4, 500);
  const skinsWard = mkWard(22, 'crates/src/skins', 5, 1200);
  const tiles: Tiles = new Map([
    [10, { wards: [bucket1, bucket2, skinsWard], lots: [], streets: [] }],
    [20, { wards: [], lots: [looseLot], streets: [] }],
    [21, { wards: [], lots: [], streets: [] }],
  ]);
  const named = tileNamedWards(tiles.get(10)!, 'crates/src', id => tiles.get(id), Infinity);
  assert.deepEqual(named.map(w => w.path), ['crates/src/skins']);
  const lots = tileLiveLots(tiles.get(10)!, 'crates/src', id => tiles.get(id), Infinity);
  assert.deepEqual(lots.map(l => l.path), ['crates/src/app.rs']);
});

test('expanded courtyard reports overflow count pointing to unwrapped src container', () => {
  const mkWard = (id: number, path: string, alive: number, loc: number): Ward => ({
    id, path, at: [0, 0], r: 10, count: alive, alive, loc, spans: [[10, -1]], hull: [], landmarks: [],
  });
  const coreWard = mkWard(10, 'crates/core', 60, 12000);
  const cliWard = mkWard(11, 'crates/cli', 3, 200);
  const srcWard = mkWard(12, 'crates/core/src', 58, 11800);
  const mods = ['repo', 'agents', 'world', 'chat', 'traces', 'feeds', 'server']
    .map((name, i) => mkWard(20 + i, `crates/core/src/${name}`, 8, 2000 - i * 150));
  const tiles: Tiles = new Map([
    [1, { wards: [cratesWard], lots: [], streets: [] }],
    [2, { wards: [coreWard, cliWard], lots: [], streets: [] }],
    [10, { wards: [srcWard], lots: [], streets: [] }],
    [12, { wards: mods, lots: [], streets: [] }],
  ]);
  const snap = { root: rootWard, tiles, opacity: () => 1 };
  const view = { x0: -1000, y0: -1000, x1: 1000, y1: 1000 };
  const camDeep: Camera = { ...baseCam, scale: 5.0, targetScale: 5.0 };
  const frame = buildCompoundVillageFrame(makeCompound(), snap, view, camDeep, true);
  assert.equal(frame.overflows.length, 1);
  assert.equal(frame.overflows[0].count, 2);
  assert.equal(frame.overflows[0].ward.path, 'crates/core/src');
});

test('recursive zoom unfolds 4+ levels deep down to individual file houses without overlaps', () => {
  const mkWard = (id: number, path: string, alive: number, loc: number): Ward => ({
    id, path, at: [0, 0], r: 10, count: alive, alive, loc, spans: [[10, -1]], hull: [], landmarks: [],
  });
  const mkLot = (path: string, loc: number): Lot => ({
    path, at: [0, 0], door: [0, 0], loc, states: [[10, 3]],
  });
  const coreWard = mkWard(10, 'crates/core', 20, 8000);
  const cliWard = mkWard(11, 'crates/cli', 4, 800);
  const repoWard = mkWard(20, 'crates/core/repo', 14, 5200);
  const worldWard = mkWard(21, 'crates/core/world', 6, 2800);
  const villageWard = mkWard(30, 'crates/core/repo/village', 10, 3600);
  const gitWard = mkWard(31, 'crates/core/repo/git', 4, 1600);
  const files = ['metrics.rs', 'layout.rs', 'history.rs', 'mod.rs', 'tests.rs', 'pack.rs', 'tile.rs', 'walk.rs', 'rank.rs', 'hull.rs']
    .map((f, i) => mkLot(`crates/core/repo/village/${f}`, 600 - i * 40));
  const tiles: Tiles = new Map([
    [1, { wards: [cratesWard], lots: [], streets: [] }],
    [2, { wards: [coreWard, cliWard], lots: [], streets: [] }],
    [10, { wards: [repoWard, worldWard], lots: [], streets: [] }],
    [20, { wards: [villageWard, gitWard], lots: [], streets: [] }],
    [30, { wards: [], lots: files, streets: [] }],
  ]);
  const snap = { root: rootWard, tiles, opacity: () => 1 };
  const comp = makeCompound('crates/core/repo/village/metrics.rs');

  let cx = 2.8; let cy = 0; let scale = districtOpenScale(comp);
  let frame = buildCompoundVillageFrame(comp, snap, { x0: -2000, y0: -2000, x1: 2000, y1: 2000 }, { ...baseCam, scale }, true);
  for (let step = 0; step < 3; step++) {
    const target = frame.nodes.find(n => n.kind === 'ward' && n.hot) || frame.nodes[0];
    assert.ok(target, `expected hot ward at step ${step}`);
    cx = target.wx; cy = target.wy;
    scale = Math.max(scale, wardZoomMinScale(target));
    const px = (cx - cy) * 32; const py = (cx + cy) * 16;
    const view = { x0: px - 500 / scale, y0: py - 400 / scale, x1: px + 500 / scale, y1: py + 400 / scale };
    const cam: Camera = { ...baseCam, scale, targetScale: scale, x: 400 - px * scale, y: 300 - py * scale };
    frame = buildCompoundVillageFrame(comp, snap, view, cam, true);
  }
  assert.ok((frame.maxDepth ?? 0) >= 3, `expected maxDepth >= 3, got ${frame.maxDepth}`);
  const leafFiles = frame.nodes.filter(n => n.kind === 'file');
  assert.equal(leafFiles.length, 10, 'all 10 leaf files should render as individual buildings');
  const hotFile = leafFiles.find(n => n.label === 'metrics.rs');
  assert.ok(hotFile?.hot, 'active file building should glow');
  assert.ok(hotFile.worldScale > 0 && hotFile.worldScale < 0.25, 'scale must shrink proportionally with depth');

  for (let i = 0; i < leafFiles.length; i++) {
    for (let j = i + 1; j < leafFiles.length; j++) {
      const a = leafFiles[i]; const b = leafFiles[j];
      const d = Math.hypot(a.wx - b.wx, a.wy - b.wy);
      assert.ok(d >= a.worldR + b.worldR - 1e-7, `${a.label} overlaps ${b.label}: ${d} < ${a.worldR + b.worldR}`);
    }
  }

  // Deep rim focus with an open right drawer must keep the containing ancestor chain expanded
  const deepZone = frame.zones.find(z => z.depth === frame.maxDepth)!;
  assert.ok(deepZone?.path, 'deepest zone must record path for breadcrumb & focus');
  const dpx = (deepZone.cx - deepZone.cy) * 32;
  const dpy = (deepZone.cx + deepZone.cy) * 16;
  const rightInset = 380;
  const drawerCam: Camera = {
    ...baseCam,
    w: 1440,
    h: 900,
    scale,
    targetScale: scale,
    x: (1440 - rightInset) * 0.5 - dpx * scale,
    y: 450 - dpy * scale,
  };
  const dView = { x0: dpx - 900 / scale, y0: dpy - 500 / scale, x1: dpx + 900 / scale, y1: dpy + 500 / scale };
  const drawerFrame = buildCompoundVillageFrame(comp, snap, dView, drawerCam, {
    focused: true,
    rightInset,
    inspectPath: deepZone.path,
  });
  assert.ok(drawerFrame.zones.some(z => z.path === deepZone.path), 'drawer-inset rim focus must keep deepest zone expanded');
});

test('multiple visible sibling wards expand simultaneously without courtyard overlap', () => {
  const mkWard = (id: number, path: string, alive: number, loc: number): Ward => ({
    id, path, at: [0, 0], r: 10, count: alive, alive, loc, spans: [[10, -1]], hull: [], landmarks: [],
  });
  const mkLot = (path: string, loc: number): Lot => ({
    path, at: [0, 0], door: [0, 0], loc, states: [[10, 3]],
  });
  const coreWard = mkWard(10, 'crates/core', 10, 4000);
  const cliWard = mkWard(11, 'crates/cli', 6, 1800);
  const tiles: Tiles = new Map([
    [1, { wards: [cratesWard], lots: [], streets: [] }],
    [2, { wards: [coreWard, cliWard], lots: [], streets: [] }],
    [10, { wards: [], lots: [mkLot('crates/core/lib.rs', 400), mkLot('crates/core/api.rs', 250)], streets: [] }],
    [11, { wards: [], lots: [mkLot('crates/cli/main.rs', 300), mkLot('crates/cli/args.rs', 180)], streets: [] }],
  ]);
  const snap = { root: rootWard, tiles, opacity: () => 1 };
  const scale = 6.5;
  const px = (2.8 - 0) * 32;
  const py = (2.8 + 0) * 16;
  const cam: Camera = { ...baseCam, w: 1440, h: 900, scale, targetScale: scale, x: 720 - px * scale, y: 450 - py * scale };
  const view = { x0: px - 900 / scale, y0: py - 500 / scale, x1: px + 900 / scale, y1: py + 500 / scale };
  const frame = buildCompoundVillageFrame(makeCompound(), snap, view, cam, true);
  const d1 = frame.zones.filter(z => z.depth === 1);
  assert.equal(d1.length, 2, 'both visible sibling wards should expand simultaneously');
  const dist = Math.hypot(d1[0].cx - d1[1].cx, d1[0].cy - d1[1].cy);
  assert.ok(dist >= d1[0].r + d1[1].r - 1e-6, `expanded sibling plazas must not overlap: ${dist} < ${d1[0].r + d1[1].r}`);
});

test('a small folder drawn on its own is a house beside its town hall, never smaller than inside a cluster', () => {
  const lone = (name: string, loc: number) => buildDistrictSubBuildings({ name, px: 0, py: 0, loc, fresh: false }).subs[0];
  for (const name of ['planning', 'protocol', 'npm', 'scripts', 'docker', 'sdks', 'src', 'tests', 'assets', 'migrations']) {
    for (const loc of [120, 567, 2900, 7500]) {
      const alone = lone(name, loc);
      const inCluster = buildDistrictSubBuildings({
        name: 'parent', px: 0, py: 0, loc, fresh: false,
        children: [{ name, path: name, loc, files: 4 }, { name: 'other', path: 'other', loc: 80, files: 1 }],
      }).subs[0];
      assert.ok(alone.rx >= inCluster.rx - 1e-9, `${name}@${loc}: footprint ${alone.rx} vs ${inCluster.rx} in a cluster`);
      assert.ok(alone.tall >= inCluster.tall, `${name}@${loc}: walls ${alone.tall} vs ${inCluster.tall} in a cluster`);
    }
  }
  for (const name of ['planning', 'protocol', 'npm', 'scripts']) {
    const house = lone(name, 120);
    assert.ok(house.tall >= 14 && house.rx >= 0.46, `${name}: a storey of wall under its roof, not a roof on the ground (${house.rx}x${house.tall})`);
  }
  const big = lone('src', 300000);
  assert.ok(big.rx > 0.8 && big.tall > 50, 'large folders keep their own, larger scale');
});

test('real multi-building clusters keep sibling roofs intact and pack interior crates strictly inside walls', () => {
  const built = buildDistrictSubBuildings({
    name: 'crates', px: 2.8, py: 0, loc: 24000, fresh: false, folderStack: 'systems', totalLoc: 24000,
    children: [
      { name: 'core', path: 'crates/core', loc: 22000, files: 40, stack: 'systems' },
      { name: 'cli', path: 'crates/cli', loc: 1200, files: 4, stack: 'systems' },
      { name: 'desktop', path: 'crates/desktop', loc: 800, files: 6, stack: 'web' },
    ],
  });
  assert.equal(built.subs.length, 3, 'one real building per child module, zero fake satellites');
  assert.deepEqual(built.subs.map(s => s.module?.path), ['crates/core', 'crates/cli', 'crates/desktop']);

  const mkWard = (id: number, path: string, alive: number, loc: number): Ward => ({
    id, path, at: [0, 0], r: 10, count: alive, alive, loc, spans: [[10, -1]], hull: [], landmarks: [],
  });
  const mkLot = (path: string, loc: number): Lot => ({
    path, at: [0, 0], door: [0, 0], loc, states: [[10, 3]],
  });
  const coreWard = mkWard(10, 'crates/core', 4, 22000);
  const cliWard = mkWard(11, 'crates/cli', 2, 1200);
  const desktopWard = mkWard(12, 'crates/desktop', 2, 800);
  const firstBucket = mkWard(20, 'crates', 4, 2000);
  const secondBucket = mkWard(21, 'crates', 4, 22000);
  const tiles: Tiles = new Map([
    [1, { wards: [cratesWard], lots: [], streets: [] }],
    [2, { wards: [firstBucket, secondBucket], lots: [], streets: [] }],
    [20, { wards: [cliWard, desktopWard], lots: [], streets: [] }],
    [10, { wards: [], lots: [mkLot('crates/core/lib.rs', 500), mkLot('crates/core/api.rs', 300), mkLot('crates/core/db.rs', 200)], streets: [] }],
    [11, { wards: [], lots: [mkLot('crates/cli/main.rs', 250)], streets: [] }],
    [12, { wards: [], lots: [mkLot('crates/desktop/app.rs', 180)], streets: [] }],
  ]);
  const comp = makeCompound();
  comp.districts[0].subs = built.subs;
  comp.districts[0].radius = built.radius;
  const snap = { root: rootWard, tiles, opacity: () => 1 };
  const coreSub = built.subs[0];
  const scale = wardZoomMinScale({ worldR: 0, depth: 1, interior: { style: 'building', rx: coreSub.rx, ry: coreSub.ry, floorZ: 0 } });
  const px = (coreSub.x - coreSub.y) * 32;
  const py = (coreSub.x + coreSub.y) * 16;
  const cam: Camera = { ...baseCam, w: 1440, h: 900, scale, targetScale: scale, x: 720 - px * scale, y: 450 - py * scale };
  const view = { x0: px - 900 / scale, y0: py - 500 / scale, x1: px + 900 / scale, y1: py + 500 / scale };
  const loading = buildCompoundVillageFrame(comp, snap, view, cam, true);
  assert.ok(loading.missing.includes(secondBucket.id), 'zoom requests the sibling tile that can contain core');
  assert.ok(loading.nodes.some(n => n.path === coreWard.path && n.interior?.style === 'building'));
  tiles.set(secondBucket.id, { wards: [coreWard], lots: [], streets: [] });
  const frame = buildCompoundVillageFrame(comp, snap, view, cam, true);
  assert.ok((frame.buildingCutaways?.get('crates:0') || 0) >= 0.8, 'core roof should lift cleanly');
  const shell = frame.shells?.find(s => s.path === 'crates/core');
  assert.ok(shell, 'core cutaway shell should exist');
  const crates = frame.nodes.filter(n => n.interior?.style === 'crate' && n.path.startsWith('crates/core/'));
  assert.equal(crates.length, 3, 'all 3 files render as interior crates');
  for (const c of crates) {
    assert.ok(Math.abs(c.wx - shell.cx) + (c.interior?.rx || 0) <= shell.rx + 1e-6, `${c.label} stays inside X walls`);
    assert.ok(Math.abs(c.wy - shell.cy) + (c.interior?.ry || 0) <= shell.ry + 1e-6, `${c.label} stays inside Y walls`);
  }
});

test('multi-level bucket tiles expose nested wards and loose files without vanishing while loading', () => {
  const mkWard = (id: number, path: string, alive: number, loc: number): Ward => ({
    id, path, at: [0, 0], r: 10, count: alive, alive, loc, spans: [[10, -1]], hull: [], landmarks: [],
  });
  const nestedLot: Lot = { path: 'crates/deep.rs', at: [0, 0], door: [0, 0], loc: 220, states: [[10, 3]] };
  const rootB1 = mkWard(10, '', 1, 220);
  const rootB2 = mkWard(11, '', 1, 220);
  const distB1 = mkWard(20, 'crates', 1, 220);
  const distB2 = mkWard(21, 'crates', 1, 220);
  const loadingTiles: Tiles = new Map([
    [1, { wards: [rootB1], lots: [], streets: [] }],
    [10, { wards: [rootB2], lots: [], streets: [] }],
    [11, { wards: [cratesWard], lots: [], streets: [] }],
    [2, { wards: [distB1], lots: [], streets: [] }],
    [20, { wards: [distB2], lots: [], streets: [] }],
  ]);
  const view = { x0: -1000, y0: -1000, x1: 1000, y1: 1000 };
  const camNear: Camera = { ...baseCam, scale: districtOpenScale(), targetScale: districtOpenScale() };
  const loadingFrame = buildCompoundVillageFrame(makeCompound(), { root: rootWard, tiles: loadingTiles, opacity: () => 1 }, view, camNear, true);
  assert.equal(loadingFrame.districtUnfold.size, 0, 'district must not vanish while nested bucket tiles are still loading');
  assert.ok(loadingFrame.missing.includes(21));

  const readyTiles = new Map(loadingTiles);
  readyTiles.set(21, { wards: [], lots: [nestedLot], streets: [] });
  const readyFrame = buildCompoundVillageFrame(makeCompound(), { root: rootWard, tiles: readyTiles, opacity: () => 1 }, view, camNear, true);
  assert.equal(readyFrame.districtUnfold.get('crates'), 1);
  assert.deepEqual(readyFrame.nodes.map(n => n.path), ['crates/deep.rs']);
});

test('leaf and small sub-modules expand into files and mixed children when zoomed', () => {
  const mkWard = (id: number, path: string, alive: number, loc: number): Ward => ({
    id, path, at: [0, 0], r: 10, count: alive, alive, loc, spans: [[10, -1]], hull: [], landmarks: [],
  });
  const hudWard = mkWard(10, 'crates/hud', 3, 420);
  const testsWard = mkWard(11, 'crates/tests', 4, 520);
  const e2eWard = mkWard(12, 'crates/tests/e2e', 2, 260);
  const hudLots: Lot[] = [
    { path: 'crates/hud/a.ts', at: [0, 0], door: [0, 0], loc: 180, states: [[10, 3]] },
    { path: 'crates/hud/b.ts', at: [0, 0], door: [0, 0], loc: 140, states: [[10, 2]] },
    { path: 'crates/hud/c.ts', at: [0, 0], door: [0, 0], loc: 100, states: [[10, 2]] },
  ];
  const testLot: Lot = { path: 'crates/tests/smoke.test.ts', at: [0, 0], door: [0, 0], loc: 160, states: [[10, 3]] };
  const tiles: Tiles = new Map([
    [1, { wards: [cratesWard], lots: [], streets: [] }],
    [2, { wards: [hudWard, testsWard], lots: [], streets: [] }],
    [10, { wards: [], lots: hudLots, streets: [] }],
    [11, { wards: [e2eWard], lots: [testLot], streets: [] }],
  ]);
  const snap = { root: rootWard, tiles, opacity: () => 1 };
  // First verify leaf sub-module with < 8 files opens into its files when centered.
  // At 3.4 the district has begun to open while its rooms are still closed.
  const baseFrame = buildCompoundVillageFrame(makeCompound(), snap, { x0: -1000, y0: -1000, x1: 1000, y1: 1000 }, { ...baseCam, scale: 3.4 }, true);
  const hudNode = baseFrame.nodes.find(n => n.path === 'crates/hud')!;
  const testsNode = baseFrame.nodes.find(n => n.path === 'crates/tests')!;
  assert.ok(hudNode && testsNode);
  const hudScale = wardZoomMinScale(hudNode);
  const hudCenter = { x0: (hudNode.wx - hudNode.wy) * 32 - 300, y0: (hudNode.wx + hudNode.wy) * 16 - 200, x1: (hudNode.wx - hudNode.wy) * 32 + 300, y1: (hudNode.wx + hudNode.wy) * 16 + 200 };
  const hudExpanded = buildCompoundVillageFrame(makeCompound(), snap, hudCenter, { ...baseCam, scale: hudScale }, true);
  assert.ok(hudExpanded.nodes.some(n => n.kind === 'file' && n.path === 'crates/hud/a.ts'), 'leaf sub-module must unfold into files');

  // Next verify mixed sub-module (1 child ward + loose file) shows both without overlap.
  const testsScale = wardZoomMinScale(testsNode);
  const testsCenter = { x0: (testsNode.wx - testsNode.wy) * 32 - 300, y0: (testsNode.wx + testsNode.wy) * 16 - 200, x1: (testsNode.wx - testsNode.wy) * 32 + 300, y1: (testsNode.wx + testsNode.wy) * 16 + 200 };
  const testsExpanded = buildCompoundVillageFrame(makeCompound(), snap, testsCenter, { ...baseCam, scale: testsScale }, true);
  assert.ok(testsExpanded.nodes.some(n => n.kind === 'ward' && n.path === 'crates/tests/e2e'));
  assert.ok(testsExpanded.nodes.some(n => n.kind === 'file' && n.path === 'crates/tests/smoke.test.ts'));
});

test('districtZoomMinScale guarantees large districts unfold on drawer-inset viewports and satellite buildings are clickable', () => {
  const comp = makeCompound();
  const d = comp.districts[0];
  d.radius = 5.8;
  d.subs = [
    { x: d.x, y: d.y, rx: 0.9, ry: 0.9, tall: 40, roofH: 12, roofStyle: 'gableX', shape: 'box', chimney: false, arch: 'foundry', tier: 2, townStyle: 'citadel', seed: 1, stories: 2, masonry: 0.8, fresh: false, roof: '#8e5242', isMain: true, peakZ: 60 },
    { x: d.x + 3.6, y: d.y - 2.2, rx: 0.45, ry: 0.45, tall: 20, roofH: 8, roofStyle: 'gableX', shape: 'box', chimney: false, arch: 'foundry', tier: 1, townStyle: 'citadel', seed: 2, stories: 1, masonry: 0.6, fresh: false, roof: '#8e5242', isMain: false, peakZ: 30 },
  ];
  const vp = { w: 1200, h: 750, rightInset: 380 };
  const minScale = districtZoomMinScale(comp, d);
  const goal = areaToCamera(d.x, d.y, d.radius + 0.35, vp, { maxScale: 7.6, minScale });
  const tiles: Tiles = new Map([
    [1, { wards: [cratesWard], lots: [], streets: [] }],
    [2, { wards: [], lots: [liveLot], streets: [] }],
  ]);
  const frame = buildCompoundVillageFrame(comp, { root: rootWard, tiles, opacity: () => 1 }, { x0: -2000, y0: -2000, x1: 2000, y1: 2000 }, { ...baseCam, scale: goal.scale }, true);
  assert.equal(frame.districtUnfold.get('crates'), 1, 'large district must fully unfold after double-click or zoom chip');

  const hits = createHitRegistry();
  const env = { cam: { ...baseCam, scale: 1 }, hits, state: { factories: [comp.f], tlLive: true } as unknown as RenderEnv['state'], nowMs: Date.now(), reducedMotion: true } as RenderEnv;
  registerWorldHits(env, { compounds: [comp], freeNodes: [], metas: [], repoRoads: [], trees: [], bounds: { minX: -10, maxX: 10, minY: -10, maxY: 10, topZ: 90 }, liveMode: true, epochMs: null }, 0);
  const sat = d.subs[1];
  const [sx, sy] = toScreen(env.cam, sat.x, sat.y, 3 + sat.tall * 0.65);
  const hit = hitAt(hits, sx, sy, 1);
  assert.equal(hit?.kind, 'folder');
  assert.equal(hit?.folder?.name, 'crates');
});
