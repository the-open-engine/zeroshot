import assert from 'node:assert/strict';
import test from 'node:test';
import { drawBlueprintClearing, drawStarcraftClearing, sampleAoeGroundPoint, sampleAoeGroundTile } from '../src/clearing-render';
import { drawAoeClearing, nativeTownLayer, nearClearings, patchLook, sameLook } from '../src/ground-patch';
import { coastContentKey } from '../src/aoe-terrain';
import { coastField } from '../src/coast-field';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { distPtSeg } from '../src/math';
import { clearingFraction, computeSettlementClearings, FOREST_CORRIDOR_HALF, type SettlementClearing } from '../src/settlement-clearing';
import type { Compound, World } from '../src/world-types';
import { landElevation, sampleCoastTileRgb } from '../src/world-coast';
import type { Factory } from '../src/factory-types';
import { makeStubCtx, testGeometry } from './skin-fixture';
import { buildGround } from '../src/ground/index';
import { testState } from './state-fixture';

function busyFactory(name: string, now: number, ruinAgeDays = 0): Factory {
  const lastAt = new Date(now - ruinAgeDays * 86_400_000).toISOString();
  return {
    factory: name,
    kind: 'repo',
    repoRoot: `/tmp/${name}`,
    settlement: { totalLoc: 95_000, totalCommits: 320, firstAt: '2025-01-01T00:00:00Z', lastAt },
    folders: [
      { name: 'src', loc: 36_000, files: 42 },
      { name: 'web', loc: 24_000, files: 30 },
      { name: 'crates', loc: 18_000, files: 22 },
      { name: 'tests', loc: 11_000, files: 15 },
      { name: 'docs', loc: 6_000, files: 9 },
    ],
    pipeline: {
      state: 'ready',
      mainCi: 'passing',
      backlog: { total: 12, items: [{ number: 1, title: 'Ship it', priority: 'p0', priorityRank: 0 }] },
      pullRequests: [
        { number: 10, title: 'Feature A', url: 'https://example.com/10', branch: 'feat/a', ci: 'passing', reviewDecision: 'APPROVED' },
        { number: 11, title: 'Fix B', url: 'https://example.com/11', branch: 'fix/b', ci: 'failing' },
      ],
      mergeQueue: [{ position: 1, state: 'AWAITING_CHECKS', prNumber: 12, branch: 'feat/c' }],
      release: { tag: 'v1.2.0', publishedAt: lastAt },
      recentFailures: [{ id: 'f1', title: 'Rollback', kind: 'rollback', atMs: now - 3_600_000, ageHours: 1 }],
    },
  };
}

function buildCluster(now = Date.parse('2026-12-09T12:00:00Z')) {
  const state = testState();
  state.factories = [
    busyFactory('alpha', now),
    busyFactory('beta', now),
    busyFactory('gamma', now, 180),
    busyFactory('delta', now),
  ];
  state.relations = [
    { from: 'alpha', to: 'beta', kind: 'dep' },
    { from: 'beta', to: 'gamma', kind: 'dep' },
    { from: 'alpha', to: 'delta', kind: 'submodule' },
  ];
  return buildWorld(state, createLayoutCache(), now);
}

test('Voronoi-clamped clearings never overlap and preserve a minimum woodland corridor between neighbours', () => {
  const world = buildCluster();
  assert.equal(world.compounds.length, 4);

  for (const comp of world.compounds) {
    assert.ok(comp.clearing, `${comp.f.factory} should have a computed clearing`);
    assert.ok(comp.clearing.pts.length >= 24);
    for (const d of comp.districts) {
      assert.ok(clearingFraction(comp.clearing, d.x, d.y) < 1.0, `${comp.f.factory}/${d.name} sits inside its clearing`);
    }
    const pr = comp.pipeline?.prYard;
    assert.ok(pr && clearingFraction(comp.clearing, pr.x, pr.y) < 1.0, `${comp.f.factory} Pull requests socket sits inside its clearing`);
    const bl = comp.pipeline?.backlogDepot;
    assert.ok(bl && clearingFraction(comp.clearing, bl.x, bl.y) < 1.0, `${comp.f.factory} Issues socket sits inside its clearing`);
  }

  for (let i = 0; i < world.compounds.length; i++) {
    for (let j = i + 1; j < world.compounds.length; j++) {
      const a = world.compounds[i], b = world.compounds[j];
      const dx = b.cx - a.cx, dy = b.cy - a.cy;
      const dist = Math.hypot(dx, dy);
      const ux = dx / dist, uy = dy / dist;
      const mx = (a.cx + b.cx) * 0.5, my = (a.cy + b.cy) * 0.5;
      const maxProjA = Math.max(...a.clearing!.pts.map(([x, y]) => (x - mx) * ux + (y - my) * uy));
      const minProjB = Math.min(...b.clearing!.pts.map(([x, y]) => (x - mx) * ux + (y - my) * uy));
      const corridorGap = minProjB - maxProjA;
      assert.ok(
        corridorGap >= FOREST_CORRIDOR_HALF * 2 - 1e-6,
        `${a.f.factory}–${b.f.factory} clearing gap ${corridorGap.toFixed(2)} must be >= ${FOREST_CORRIDOR_HALF * 2}`,
      );
    }
  }
});

test('vegetation carves village interiors, grows border woodland belts, and keeps roads clear', () => {
  const world = buildCluster();
  const clearings = world.compounds.map(c => c.clearing!);
  const roadSegs: number[][] = [];
  for (const comp of world.compounds) {
    for (const d of comp.districts) {
      for (let i = 0; i + 1 < d.road.length; i++) roadSegs.push([...d.road[i], ...d.road[i + 1]]);
    }
  }
  for (const road of world.repoRoads) {
    if (!road.onGround) continue;
    for (let i = 0; i + 1 < road.pts.length; i++) roadSegs.push([...road.pts[i], ...road.pts[i + 1]]);
  }

  let borderTrees = 0;
  for (const [tx, ty] of world.trees) {
    const wx = tx + 0.5, wy = ty + 0.5;
    let minFrac = Infinity;
    for (const clearing of clearings) {
      const f = clearingFraction(clearing, wx, wy);
      if (f < minFrac) minFrac = f;
    }
    assert.ok(minFrac >= 0.92 - 1e-6, `tree at (${wx.toFixed(2)}, ${wy.toFixed(2)}) intruded into clearing (${minFrac.toFixed(2)})`);
    for (const seg of roadSegs) {
      assert.ok(distPtSeg(wx, wy, seg) >= 0.85 - 1e-6, `tree at (${wx.toFixed(2)}, ${wy.toFixed(2)}) encroached on road`);
    }
    if (minFrac >= 1.015 && minFrac <= 1.65) borderTrees++;
  }
  assert.ok(borderTrees >= 24, `expected lush woodland border belt around clearings, got only ${borderTrees} border trees`);
});

test('all three skin clearing renderers draw cleanly without Path2D', () => {
  const world = buildCluster();
  for (const draw of [drawAoeClearing, drawStarcraftClearing, drawBlueprintClearing]) {
    const ctx = makeStubCtx();
    for (const comp of world.compounds) draw(ctx as unknown as CanvasRenderingContext2D, comp);
    assert.ok(ctx.calls >= world.compounds.length, `expected canvas draw calls, got ${ctx.calls}`);
  }
});

test('ground footprint, woodland reach, and AoE pixel materials scale with village size and dormancy', () => {
  const now = Date.parse('2026-12-09T12:00:00Z');
  const state = testState();
  state.factories = [
    {
      factory: 'tiny-camp', kind: 'repo', repoRoot: '/tmp/tiny-camp',
      settlement: { totalLoc: 350, totalCommits: 5, firstAt: '2026-11-01T00:00:00Z', lastAt: '2026-12-09T10:00:00Z' },
      folders: [{ name: 'src', loc: 350, files: 3 }],
    },
    {
      factory: 'grand-citadel', kind: 'repo', repoRoot: '/tmp/grand-citadel',
      settlement: { totalLoc: 1_250_000, totalCommits: 2400, firstAt: '2023-01-01T00:00:00Z', lastAt: '2026-12-09T10:00:00Z' },
      folders: Array.from({ length: 10 }, (_, i) => ({ name: `mod-${i}`, loc: 125_000, files: 90 })),
    },
    {
      factory: 'ruined-citadel', kind: 'repo', repoRoot: '/tmp/ruined-citadel',
      settlement: { totalLoc: 1_250_000, totalCommits: 2400, firstAt: '2023-01-01T00:00:00Z', lastAt: '2026-06-01T10:00:00Z' },
      folders: Array.from({ length: 10 }, (_, i) => ({ name: `mod-${i}`, loc: 125_000, files: 90 })),
    },
  ];
  const world = buildWorld(state, createLayoutCache(), now);
  const [camp, citadel, ruined] = ['tiny-camp', 'grand-citadel', 'ruined-citadel'].map(name => world.compounds.find(c => c.f.factory === name)!);
  assert.ok(camp.clearing && citadel.clearing && ruined.clearing);
  assert.ok(camp.clearing.maxR < citadel.clearing.maxR * 0.55, `camp (${camp.clearing.maxR.toFixed(2)}) should stay much smaller than citadel (${citadel.clearing.maxR.toFixed(2)})`);

  // Tiny camp has minimal center tint and zero forced woodland-floor halo outside its clearing.
  const campCenter = sampleAoeGroundTile(camp.clearing, Math.floor(camp.cx), Math.floor(camp.cy), {
    maturity: camp.maturity, isFactory: false, ruin: 0, others: [],
  });
  const citadelCenter = sampleAoeGroundTile(citadel.clearing, Math.floor(citadel.cx), Math.floor(citadel.cy), {
    maturity: citadel.maturity, isFactory: false, ruin: 0, others: [],
  });
  const ruinedCenter = sampleAoeGroundTile(ruined.clearing, Math.floor(ruined.cx), Math.floor(ruined.cy), {
    maturity: ruined.maturity, isFactory: false, ruin: ruined.ruin, others: [],
  });
  assert.ok(citadelCenter && ruinedCenter);
  assert.ok(!campCenter || campCenter[3] < citadelCenter[3] * 0.4, 'citadel core ground must be far stronger than a tiny camp');
  assert.ok(citadelCenter[0] > ruinedCenter[0], 'living citadel stone should be warmer than ruined citadel ash-slate');
  const outsideCamp = sampleAoeGroundTile(camp.clearing, Math.floor(camp.cx + camp.clearing.maxR + 2), Math.floor(camp.cy), {
    maturity: camp.maturity, isFactory: false, ruin: 0, others: [],
  });
  assert.equal(outsideCamp, null, 'tiny frontier camp should not paint a dark woodland halo');

  // Sub-tile sampling across the citadel clearing edge feathers continuously without abrupt square jumps.
  const alphas: number[] = [];
  for (let i = 0; i <= 24; i++) {
    const r = citadel.clearing.maxR * (0.65 + (i / 24) * 0.45);
    const s = sampleAoeGroundPoint(citadel.clearing, citadel.cx + r, citadel.cy, {
      maturity: citadel.maturity, isFactory: false, ruin: 0, others: [],
    });
    alphas.push(s ? s[3] : 0);
  }
  assert.ok(new Set(alphas.filter(a => a > 0 && a < 180)).size >= 4, `expected smooth feathered edge alpha ramp, got ${alphas}`);
});

test('work camped out at a town\'s edge leaves the forest\'s edge where it was', () => {
  const world = buildCluster();
  const comp = world.compounds[0];
  computeSettlementClearings(world.compounds);
  const before = JSON.stringify(comp.clearing);
  comp.exps = [{ x: comp.cx + comp.clearing!.maxR + 3, y: comp.cy, e: { run: 'far' } as Compound['exps'][number]['e'] }];
  comp.camp = { ...comp.camp!, x: comp.cx - comp.clearing!.maxR - 2, y: comp.cy };
  computeSettlementClearings(world.compounds);
  assert.equal(JSON.stringify(comp.clearing), before);
});

test('coastline keeps all villages, roads, and trees on dry land and surrounds the continent with sea', () => {
  const world = buildCluster();
  assert.ok(world.coast, 'expected world coastline model');
  for (const comp of world.compounds) {
    assert.ok(landElevation(world.coast, comp.cx, comp.cy) > 3, `${comp.f.factory} center must sit well inland`);
    for (const d of comp.districts) {
      assert.ok(landElevation(world.coast, d.x, d.y) > 2, `${comp.f.factory}/${d.name} must sit on dry land`);
    }
  }
  for (const road of world.repoRoads) {
    if (!road.onGround) continue;
    for (const [rx, ry] of road.pts) {
      assert.ok(landElevation(world.coast, rx, ry) > 0.5, 'ground road must stay above sea level');
    }
  }
  for (const [tx, ty] of world.trees) {
    assert.ok(landElevation(world.coast, tx + 0.5, ty + 0.5) >= 2.2 - 1e-6, 'no tree may spawn on wet beach or sea');
  }
  const farX = Math.floor(world.coast.maxX + 30);
  const farY = Math.floor(world.coast.maxY + 30);
  assert.ok(landElevation(world.coast, farX, farY) < -4, 'outer area must be deep sea');
  const seaRgb = sampleCoastTileRgb(world.coast, farX, farY, 0.5);
  assert.ok(seaRgb && seaRgb[2] > seaRgb[0] + 40, `expected deep ocean blue far outside landmass, got ${seaRgb}`);
});

test('a rebuilt town that looks the same paints from the same ground patch, and a changed one does not', () => {
  const clearing = (cx: number, r: number, radii = Array.from({ length: 8 }, () => r)): SettlementClearing => ({ cx, cy: 0, maturity: 1, pts: [], radii, maxR: Math.max(...radii) });
  const town = { maturity: 1, ruin: 0, f: { kind: 'repo' } } as unknown as Pick<Compound, 'maturity' | 'ruin' | 'f'>;
  const lookOf = (t: typeof town, c: SettlementClearing, others: SettlementClearing[]) => patchLook(t, c, nearClearings(c, others));
  const here = clearing(0, 10);
  const far = clearing(500, 10);
  const look = lookOf(town, here, [here, far]);
  const same = (other: ReturnType<typeof lookOf>) => sameLook(look, other);
  assert.ok(same(lookOf(town, clearing(0, 10), [far])), 'a new object for the same outline');
  assert.ok(same(lookOf(town, here, [here, clearing(500, 14)])), 'a far town growing changes nothing here');
  assert.ok(same(lookOf({ ...town, maturity: 1.004 }, clearing(0, 10.01), [far])), 'growth too small to see');
  assert.ok(!same(lookOf(town, clearing(0, 11), [far])), 'its outline grew');
  assert.ok(!same(lookOf({ ...town, maturity: 1.2 }, here, [far])), 'it matured');
  assert.ok(!same(lookOf({ ...town, ruin: 0.5 }, here, [far])), 'it fell into ruin');
  assert.ok(!same(lookOf(town, here, [here, clearing(20, 10)])), 'a neighbour reaches into its woods');
  // Radii that straddle a rounding boundary in turn: growing evenly by less than a step is still the same look.
  const growing = Array.from({ length: 8 }, (_, i) => clearing(0, 0, Array.from({ length: 8 }, (_, k) => 10.02 + (k === i ? 0.025 : 0.003 * i))));
  assert.ok(growing.every(c => same(lookOf(town, c, [far]))), 'an even growth of less than a step paints nothing new');
});

test('a changed town paints immediately at display density and a held frame reuses its sharp pixels', () => {
  const ctx = makeStubCtx();
  const drawn: HTMLCanvasElement[] = [];
  ctx.drawImage = (image: HTMLCanvasElement, ...[_x, _y, w, h]: number[]) => {
    assert.ok(image.width >= w && image.height >= h);
    drawn.push(image);
  };
  const fakeCanvas = () => ({ width: 0, height: 0, getContext: () => ({
    createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }), putImageData() {},
  }) });
  const g = globalThis as { document?: unknown };
  g.document = { createElement: fakeCanvas };
  try {
    const town = buildCluster().compounds[0];
    const cam = { x: -(town.cx-town.cy)*32, y: -(town.cx+town.cy)*16, scale: 1, dpr: 2, w: 100, h: 80 };
    const frame = () => { drawn.length = 0; drawAoeClearing(ctx, town, [], cam); return [...drawn]; };
    const first = frame();
    assert.ok(first.length > 0);
    assert.deepEqual(frame(), first);
    town.clearing = { ...town.clearing!, radii: town.clearing!.radii.map(r => r+1), maxR: town.clearing!.maxR+1 };
    const changed = frame();
    assert.ok(changed.every(image => !first.includes(image)));
    assert.deepEqual(frame(), changed);

    // A fast zoom must not erase terrain under the transparent town or repaint the whole town at once.
    const env = testGeometry(ctx)._env;
    Object.assign(env.cam, { scale: 5, dpr: 1, w: 620, h: 280, x: cam.x * 5, y: cam.y * 5 });
    const ground = buildGround('tiles');
    const world = { compounds: [town] } as World;
    ctx.clearRect = () => assert.fail('a town must preserve the ground below it');
    let images = 0;
    ctx.drawImage = () => { images++; };
    assert.equal(ground.drawTowns(env, world, [], true), false);
    assert.ok(images > 0, 'a preview covers the town until full resolution tiles arrive');
    assert.equal(ground.drawTowns(env, world, [], false), false);
    env.capture = true;
    assert.equal(ground.drawTowns(env, world, [], false), true);
  } finally {
    delete g.document;
  }
});

test('zooming out over more towns than one tile cache can hold settles and stops painting', () => {
  const ctx = makeStubCtx(), env = testGeometry(ctx)._env;
  Object.assign(env.cam, { x: 0, y: 0, w: 256, h: 256, dpr: 1, scale: 1 / 256 });
  const town = buildCluster().compounds[0];
  // Distinct towns share one screen tile at this scale. Each needs its own transparent layer.
  const compounds = Array.from({ length: 52 }, (_, i) => ({
    ...town, townId: String(i),
    clearing: { ...town.clearing!, cx: 512 + 64 * (i % 8), cy: 64 * Math.floor(i / 8) },
  }));
  const world = { compounds } as World;
  const ground = buildGround('tiles');
  let paints = 0;
  const g = globalThis as { document?: unknown };
  g.document = { createElement: () => ({ getContext: () => ({
    createImageData: (w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }),
    putImageData() { paints++; },
  }) }) };
  try {
    assert.equal(ground.drawTowns(env, world, [], true), false);
    const settle = () => ground.drawTowns(env, world, [], false);
    for (let i = 0; i < compounds.length && !settle(); i++) env.nowMs += 16;
    const complete = paints;
    assert.equal(settle(), true);
    assert.equal(paints, complete, 'a stationary frame reuses all town tiles');
  } finally {
    delete g.document;
  }
});

const nativeDate = (day: number) => new Date(Date.UTC(2026, 0, 1 + day)).toISOString();

function nativeRepo(name: string, commits: number, loc: number): Factory {
  return {
    factory: name, kind: 'repo', repoRoot: '/' + name, folders: [{ name: 'src', loc, files: 100 }],
    settlement: { firstAt: nativeDate(0), lastAt: nativeDate(20), totalCommits: commits, totalLoc: loc, timeline: [
      { at: nativeDate(0), total: 1, totalLoc: 0, folders: {}, folderLoc: {} },
      { at: nativeDate(20), total: commits, totalLoc: loc, folders: { src: commits }, folderLoc: { src: loc } },
    ] },
  };
}

function nativeState() {
  const state = testState();
  state.lastAt = nativeDate(30);
  state.factories = [nativeRepo('old', 40, 80000), nativeRepo('new', 12, 9000)];
  return state;
}

const nativeTowns = (world: World) => nativeTownLayer(world, world.compounds.flatMap(c => (c.clearing ? [c.clearing] : [])));

// Every snapshot rebuilds the world. Shading the full viewport again for the same land and towns costs about
// a second per frame where WebGL runs on the CPU, which froze the map between snapshots.
test('returning to unchanged towns keeps the native town layer and terrain samples', () => {
  const state = nativeState(), cache = createLayoutCache();
  const first = buildWorld(state, cache);
  const field = coastField(first.coast!, state.cam);
  buildWorld(state, cache, Date.now(), Date.parse(nativeDate(1)));
  const second = buildWorld(state, cache);
  assert.notEqual(second, first);
  assert.ok(nativeTowns(first).towns.length > 0);
  assert.equal(nativeTowns(second).content, nativeTowns(first).content);
  assert.equal(coastContentKey(second.coast), coastContentKey(first.coast));
  assert.ok(field);
  assert.strictEqual(coastField(second.coast!, { ...state.cam, x: state.cam.x + 20 }), field,
    'the first pan after replay should reuse the elevation field');
});

test('a town that grows changes the town layer key', () => {
  const state = nativeState(), cache = createLayoutCache();
  const before = nativeTowns(buildWorld(state, cache)).content;
  state.factories = [nativeRepo('old', 400, 800000), state.factories[1]];
  assert.notEqual(nativeTowns(buildWorld(state, cache)).content, before);
});
