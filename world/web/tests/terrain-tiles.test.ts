import assert from 'node:assert/strict';
import test from 'node:test';
import { coastField } from '../src/coast-field';
import { MIN_CAMERA_SCALE } from '../src/canvas-gestures';
import { paintAoeTerrain, sampleAoeTerrainRgb, terrainMaterialKey } from '../src/aoe-terrain';
import { sampleCanyonRgb } from '../src/skins/orbital-terrain';
import { fbm2, fbm3, fbm3Grad, qnoise, type NoiseGrad } from '../src/terrain-noise';
import { buildTileRasterGeom, sampleCoarseField } from '../src/terrain-surface';
import { createTerrainCache, drawTerrainTiles, INTERACTIVE_TILE_BUDGET, tileLevel } from '../src/terrain-tiles';
import { boundsInView, cameraViewRect, pointInView, TREE_PAD } from '../src/view-cull';
import { buildWorldCoast, landElevation, landElevationSlice, sliceCoastForBounds } from '../src/world-coast';
import { AOE_BASE_HOOKS, renderScene } from '../src/render-frame';
import { buildSkinIsoKit } from '../src/skin-geometry';
import { resolveSkin } from '../src/skin-contract';
import worldSkin from '../src/skins/world';
import orbital from '../src/skins/orbital';
import blueprint from '../src/skins/blueprint';
import { makeStubCtx, testGeometry, world } from './skin-fixture';

function stubCanvas() {
  const ctx = makeStubCtx();
  return { width: 0, height: 0, getContext: () => ctx } as unknown as HTMLCanvasElement;
}

function camera(over: Partial<{ x: number; y: number; scale: number }> = {}) {
  return { x: 0, y: 0, scale: 0.5, dpr: 2, w: 1200, h: 800, ...over };
}

test('every visible pixel is covered once with native or denser imagery from the first frame of a camera cut', () => {
  const ctx = makeStubCtx(), cache = createTerrainCache(stubCanvas);
  for (const scale of [MIN_CAMERA_SCALE, 0.14, 0.25, 0.53, 1, 1.4, 8, 180, 0.33]) {
    for (const dpr of [1, 1.25, 2, 3]) {
      const cam = { x: 31.31, y: -53.63, w: 311, h: 157, scale, dpr };
      const w = Math.round(cam.w * dpr), h = Math.round(cam.h * dpr);
      const hits = new Uint8Array(w * h);
      ctx.drawImage = (img: HTMLCanvasElement, ...[x, y, dw, dh]: number[]) => {
        assert.ok(Number.isInteger(x) && Number.isInteger(y));
        assert.ok(dw <= img.width && dh <= img.height, `stretched ${img.width}x${img.height} to ${dw}x${dh}`);
        for (let j = Math.max(0, y); j < Math.min(h, y + dh); j++) {
          for (let i = Math.max(0, x); i < Math.min(w, x + dw); i++) hits[j * w + i]++;
        }
      };
      drawTerrainTiles(ctx, cam, cache, (_ctx, tile) => assert.ok(tile.scale >= scale * dpr));
      assert.ok(hits.every(n => n === 1), 'no gaps or overlaps');
    }
  }
});

test('panning, reversing zoom and revisiting a date reuse unchanged visible tiles', () => {
  const cache = createTerrainCache(stubCanvas), ctx = makeStubCtx();
  const cam = { ...camera(), dpr: 1, scale: 1, w: 512, h: 256 };
  let paints = 0;
  const paint = () => { paints++; };
  const draw = (x: number, scale: number, east: string) => drawTerrainTiles(ctx, { ...cam, x, scale }, cache, paint,
    { material: tile => tile.x < 0 ? east : 'sea' });
  draw(0, 1, 'coast A');
  assert.equal(paints, 2);
  draw(0, 1, 'coast B');
  assert.equal(paints, 3, 'a changed coastline only paints the affected tile');
  draw(0, 1, 'coast A');
  assert.equal(paints, 3);
  draw(-5, 1, 'coast A');
  assert.equal(paints, 4, 'only the new column is painted');
  draw(0, 4, 'coast A');
  const afterZoom = paints;
  draw(0, 1, 'coast A');
  assert.equal(paints, afterZoom);
  assert.equal(tileLevel(1.01), tileLevel(1.17), 'nearby zooms share a density');
});

test('interactive zoom reprojects settled tiles with zero CPU paints and settles cleanly once motion stops', () => {
  const cache = createTerrainCache(stubCanvas), ctx = makeStubCtx();
  let paints = 0;
  let draws = 0;
  ctx.drawImage = () => { draws++; };
  const paint = () => { paints++; };
  const base = { x: 0, y: 0, w: 512, h: 512, dpr: 2, scale: 0.5 };
  assert.equal(drawTerrainTiles(ctx, base, cache, paint, { interactive: false }), true);
  const settledPaints = paints;
  assert.ok(settledPaints > 0);

  // Zooming in across multiple tile buckets during active input paints zero new CPU tiles.
  draws = 0;
  for (const scale of [0.65, 0.9, 1.35, 1.9]) {
    assert.equal(drawTerrainTiles(ctx, { ...base, scale }, cache, paint, { interactive: true }), false);
  }
  assert.equal(paints, settledPaints, 'interactive zoom-in must reproject settled tiles instead of rasterizing');
  assert.ok(draws > 0, 'reprojected frames must still composite cached tiles');

  // Once input settles, native-density tiles paint and report settled = true.
  assert.equal(drawTerrainTiles(ctx, { ...base, scale: 1.9 }, cache, paint, { interactive: false }), true);
  assert.ok(paints > settledPaints, 'settle pass paints fresh native-DPR tiles');

  // Fast pan into uncached ground clears stale frame pixels and caps synchronous CPU paints per frame.
  let cleared = 0;
  ctx.clearRect = () => { cleared++; };
  const beforePan = paints;
  assert.equal(
    drawTerrainTiles(ctx, { ...base, scale: 1.9, x: -4096 }, cache, paint, { interactive: true }),
    false,
  );
  assert.equal(cleared, 1, 'interactive frame must clear stale pixels before budget-limited tiles');
  assert.equal(paints - beforePan, INTERACTIVE_TILE_BUDGET, 'interactive pan caps fresh paints per frame');

  // Extreme 100x interactive zoom-out walks only cached tiles instead of scanning the old-level grid.
  draws = 0;
  let materialCalls = 0;
  const beforeExtreme = paints;
  assert.equal(
    drawTerrainTiles(ctx, { ...base, scale: 0.02 }, cache, paint, {
      interactive: true,
      material: () => { materialCalls++; return ''; },
    }),
    false,
  );
  assert.ok(paints - beforeExtreme <= INTERACTIVE_TILE_BUDGET);
  assert.ok(draws > paints - beforeExtreme, 'cached settledLevel tiles underlay extreme zoom-out');
  assert.ok(materialCalls <= cache.tiles.size + 16, `underlay must stay O(cache), got ${materialCalls} material calls`);
});

test('camera input during playback reuses painted terrain, then restores detail when input stops', () => {
  const env = testGeometry(makeStubCtx())._env;
  const cache = createTerrainCache(stubCanvas);
  let paints = 0;
  const skin = resolveSkin({
    id: 'custom', hooks: { drawTerrain: () => { paints++; }, drawGroundLayers: () => {} },
  }, worldSkin.tokens, AOE_BASE_HOOKS);
  const frame = () => renderScene(env, { terrainCache: cache, t: 0, skin, buildIsoKit: buildSkinIsoKit });
  Object.assign(env.cam, camera());
  env.state.tlPlaying = true;
  frame();
  assert.ok(paints > 0);
  paints = 0;
  env.state.lastMapInputMs = env.nowMs = 1000;
  env.cam.scale *= 2;
  assert.equal(frame(), false, 'the player still owes a full resolution redraw');
  assert.equal(paints, 0);
  env.nowMs += 200;
  assert.equal(frame(), true);
  assert.ok(paints > 0);
});

for (const style of [worldSkin, blueprint, orbital]) {
  test(`${style.id} without WebGL covers zoom-out and restores detail without blocking the next gesture`, () => {
    const ctx = makeStubCtx(), env = testGeometry(ctx)._env, cache = createTerrainCache(stubCanvas);
    Object.assign(env.cam, { x: 0, y: 0, w: 1024, h: 512, scale: 1, dpr: 1 });
    let covered = false;
    ctx.drawImage = (_image: HTMLCanvasElement, ...[x, y, w, h]: number[]) => {
      if (x === 0 && y === 0 && w >= env.cam.w && h >= env.cam.h) covered = true;
    };
    const skin = resolveSkin(style, worldSkin.tokens, AOE_BASE_HOOKS);
    const frame = () => renderScene(env, { terrainCache: cache, t: 0, skin, buildIsoKit: buildSkinIsoKit });
    assert.equal(frame(), true);
    env.state.lastMapInputMs = env.nowMs = 1000;
    env.cam.scale = 0.125;
    assert.equal(frame(), false);
    assert.ok(covered, 'newly exposed ground has a backdrop even outside the old map tiles');
    env.nowMs += 200;
    assert.equal(frame(), false, 'the first frame after zoom must not rasterize the whole viewport');
    for (let i = 0; i < 8 && !frame(); i++) env.nowMs += 16;
    assert.equal(frame(), true, 'the full-density pass eventually finishes');
    assert.equal(cache.settledLevel, tileLevel(env.cam.scale));

    env.state.lastMapInputMs = env.nowMs;
    env.cam.scale = 2;
    assert.equal(frame(), false);
    env.capture = true;
    assert.equal(frame(), true, 'a capture taken mid-zoom needs full detail immediately');
  });
}

test('coast geometry survives a camera zoom while the shader samples it at the new display density', () => {
  const coast = { lobes: [{ x: 0, y: 0, r: 14 }], roadSegs: [], minX: -14, maxX: 14, minY: -14, maxY: 14, key: 'island' };
  const grid = coastField(coast, camera())!;
  assert.strictEqual(coastField(coast, camera({ scale: 12, x: -83 })), grid);
  const x = 14, y = 0;
  const index = (y - grid.y) / grid.step * grid.width + (x - grid.x) / grid.step;
  assert.ok(Math.abs(grid.data[index] - landElevation(coast, x, y)) < 1e-5);
  const wide = { ...coast, minX: -10000, maxX: 10000 };
  const window = coastField(wide, camera({ scale: 0.01 }))!;
  assert.ok(window.width <= 512 && window.height <= 512);
  assert.equal(coastField(wide, camera({ scale: 1, x: 1e8 })), null);
});

test('offscreen towns skip painting and a long pan bounds retained tile memory', () => {
  const cache = createTerrainCache(stubCanvas), ctx = makeStubCtx();
  const cam = { ...camera(), w: 128, h: 128 };
  drawTerrainTiles(ctx, cam, cache, () => assert.fail('offscreen'), { bounds: { x0: 1010, x1: 1015, y0: 0, y1: 100 } });
  for (let i = 0; i < 100; i++) drawTerrainTiles(ctx, { ...cam, x: i * 1024 }, cache, () => {});
  assert.equal(cache.tiles.size, 48);
});

test('culling keeps what the camera can see, including tall sprites rising into view', () => {
  const view = cameraViewRect({ x: 600, y: 400, scale: 1, w: 1200, h: 800 });
  assert.equal(pointInView(view, 0, 0, TREE_PAD), true);
  assert.equal(pointInView(view, 40, 0, TREE_PAD), false);
  // Ground point just below the bottom edge: its crown still shows.
  assert.equal(pointInView(view, 13, 13, TREE_PAD), true);
  assert.equal(boundsInView(view, { x1: -2, y1: -2, x2: 2, y2: 2 }, 0), true);
  assert.equal(boundsInView(view, { x1: 60, y1: -2, x2: 64, y2: 2 }, 160), false);
});

test('quintic fBM stays bounded and its analytic gradient matches finite differences', () => {
  const g: NoiseGrad = [0, 0, 0];
  const eps = 1e-4;
  for (const [x, y] of [[0.37, 1.82], [-4.25, 2.91], [11.6, -7.4]]) {
    const q = qnoise(x, y);
    const f2 = fbm2(x, y);
    const f3 = fbm3(x, y);
    assert.ok(q >= 0 && q <= 1 && f2 >= 0 && f2 <= 1 && f3 >= 0 && f3 <= 1);
    fbm3Grad(x, y, g);
    assert.ok(Math.abs(g[0] - f3) < 1e-9);
    const numDx = (fbm3(x + eps, y) - fbm3(x - eps, y)) / (2 * eps);
    const numDy = (fbm3(x, y + eps) - fbm3(x, y - eps)) / (2 * eps);
    assert.ok(Math.abs(g[1] - numDx) < 1e-3, `dx mismatch: ${g[1]} vs ${numDx}`);
    assert.ok(Math.abs(g[2] - numDy) < 1e-3, `dy mismatch: ${g[2]} vs ${numDy}`);
  }
});

test('padded terrain tile geometry aligns exact world coordinates across shared tile borders', () => {
  const tileA = buildTileRasterGeom({ x: 0, y: 0, scale: 1.5, dpr: 1, w: 512, h: 512 }, 512, 512, 2);
  const tileRight = buildTileRasterGeom({ x: -512, y: 0, scale: 1.5, dpr: 1, w: 512, h: 512 }, 512, 512, 2);
  const tileBelow = buildTileRasterGeom({ x: 0, y: -512, scale: 1.5, dpr: 1, w: 512, h: 512 }, 512, 512, 2);
  // Last interior column of tileA (su = gw) equals left overlap column of tileRight (su = 0).
  assert.ok(Math.abs(tileA.wx0 + tileA.gw * tileA.dwxCol - tileRight.wx0) < 1e-9);
  assert.ok(Math.abs(tileA.wy0 + tileA.gw * tileA.dwyCol - tileRight.wy0) < 1e-9);
  // Right overlap column of tileA (su = gw + 1) equals first interior column of tileRight (su = 1).
  assert.ok(Math.abs(tileA.wx0 + (tileA.gw + 1) * tileA.dwxCol - (tileRight.wx0 + tileRight.dwxCol)) < 1e-9);
  // Last interior row of tileA (sv = gh) equals top overlap row of tileBelow (sv = 0).
  assert.ok(Math.abs(tileA.wx0 + tileA.gh * tileA.dwxRow - tileBelow.wx0) < 1e-9);
  assert.ok(Math.abs(tileA.wy0 + tileA.gh * tileA.dwyRow - tileBelow.wy0) < 1e-9);
  // Coarse-to-fine scalar grids sample identical boundary nodes on adjacent tiles (zero seam).
  const fn = (wx: number, wy: number) => Math.sin(wx * 0.37) + Math.cos(wy * 0.29);
  const coarseA = sampleCoarseField(tileA, 4, fn);
  const copyA = new Float32Array(coarseA.values.slice(0, coarseA.cw * coarseA.ch));
  const coarseRight = sampleCoarseField(tileRight, 4, fn);
  for (let cv = 0; cv < coarseA.ch; cv++) {
    // Node cu=65 (px=512) of tileA matches node cu=1 (px=0) of tileRight identically.
    assert.ok(Math.abs(copyA[cv * coarseA.cw + 65] - coarseRight.values[cv * coarseRight.cw + 1]) < 1e-6);
  }
});

test('coastline tile slicing classifies deep sea, deep inland, and exact shoreline slices', () => {
  const coast = buildWorldCoast(world.compounds, world.freeNodes, world.metas, world.repoRoads);
  assert.ok(coast);
  assert.equal(sliceCoastForBounds(coast, { minWx: coast.maxX + 40, maxWx: coast.maxX + 50, minWy: 0, maxWy: 10 }), 'sea');
  const c0 = world.compounds[0];
  assert.equal(sliceCoastForBounds(coast, { minWx: c0.cx - 0.2, maxWx: c0.cx + 0.2, minWy: c0.cy - 0.2, maxWy: c0.cy + 0.2 }), 'land');
  const shoreBox = { minWx: coast.maxX - 4, maxWx: coast.maxX + 4, minWy: -4, maxWy: 4 };
  const slice = sliceCoastForBounds(coast, shoreBox);
  assert.ok(typeof slice === 'object');
  const full = landElevation(coast, coast.maxX, 0);
  const sliced = landElevationSlice(slice, coast.maxX, 0);
  assert.ok(Math.abs(full - sliced) < 1e-4, `shore elevation mismatch: ${full} vs ${sliced}`);
});

test('a skin that shades inland elevation keeps it on tiles far from the shore', () => {
  const island = (hill: number) => ({
    lobes: [{ x: 0, y: 0, r: 60 }, { x: 8, y: 0, r: hill }], roadSegs: [],
    minX: -70, maxX: 70, minY: -70, maxY: 70, key: `island ${hill}`,
  });
  const inland = { minWx: -2, maxWx: 2, minWy: -2, maxWy: 2 };
  assert.equal(sliceCoastForBounds(island(20), inland), 'land');
  const slice = sliceCoastForBounds(island(20), inland, { flatInland: false });
  assert.ok(typeof slice === 'object');
  assert.equal(landElevationSlice(slice, 1, 1), landElevation(island(20), 1, 1));
  const coast = island(20);
  const heights = (flatInland?: boolean) => {
    const grid = coastField(coast, camera(), flatInland)!;
    return grid.data[(0 - grid.y) / grid.step * grid.width + (0 - grid.x) / grid.step];
  };
  assert.equal(heights(), 12, 'World only needs to know that this is land');
  assert.ok(Math.abs(heights(false) - landElevation(island(20), 0, 0)) < 1e-4);
  const tile = { x: 128, y: 128, w: 256, h: 256, dpr: 1, scale: 4 };
  assert.equal(terrainMaterialKey(tile, island(20)), terrainMaterialKey(tile, island(58)));
  assert.notEqual(terrainMaterialKey(tile, island(20), false), terrainMaterialKey(tile, island(58), false));
});

test('open water varies across the map and lightens in the shallows', () => {
  const rgb: [number, number, number] = [0, 0, 0];
  sampleAoeTerrainRgb(0, 0, -12, rgb);
  const first = [...rgb];
  sampleAoeTerrainRgb(64, -32, -12, rgb);
  assert.notDeepEqual(rgb, first);
  const deepGreen = rgb[1];
  sampleAoeTerrainRgb(64, -32, -0.05, rgb, 1);
  assert.ok(rgb[1] > deepGreen);
});

test('continuous World and Orbital terrain samplers vary smoothly across sub-tile coordinates', () => {
  const a: [number, number, number] = [0, 0, 0];
  const b: [number, number, number] = [0, 0, 0];
  const meadowColors = new Set<string>();
  const canyonColors = new Set<string>();
  for (let i = 0; i < 40; i++) {
    const u = i * 0.08;
    sampleAoeTerrainRgb(u, u * 0.7, 5, a);
    sampleAoeTerrainRgb(u + 0.04, (u + 0.04) * 0.7, 5, b);
    meadowColors.add(a.join(','));
    assert.ok(Math.abs(a[0] - b[0]) < 24 && Math.abs(a[1] - b[1]) < 24, 'meadow must vary smoothly without block jumps');
    sampleCanyonRgb(u, u * 0.7, a);
    sampleCanyonRgb(u + 0.04, (u + 0.04) * 0.7, b);
    canyonColors.add(a.join(','));
    assert.ok(Math.abs(a[0] - b[0]) < 28 && Math.abs(a[1] - b[1]) < 28, 'canyon must vary smoothly without block jumps');
  }
  assert.ok(meadowColors.size > 15, `expected rich continuous meadow shading, got ${meadowColors.size} tones`);
  assert.ok(canyonColors.size > 15, `expected rich continuous canyon shading, got ${canyonColors.size} tones`);
  // Headless smoke check for the World painter; skins.test.ts paints Orbital terrain through its hook.
  const ctx = makeStubCtx();
  paintAoeTerrain(ctx, camera(), 512, 512, { coast: null });
  assert.ok(ctx.calls >= 2);
});
