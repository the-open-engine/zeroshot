import assert from 'node:assert/strict';
import test from 'node:test';
import { existsSync, readFileSync } from 'node:fs';
import { AOE_BASE_HOOKS } from '../src/render-frame';
import { layers } from '../src/layers/registry';
import { drawLayers, layerDraw } from '../src/layers/runtime';
import { pipelineLayer } from '../src/layers/pipeline/layer';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import * as contract from '../src/skin-contract';
import type { DrawItem, RenderEnv, Selection } from '../src/world-types';
import worldSkin from '../src/skins/world';
import orbital from '../src/skins/orbital';
import blueprint from '../src/skins/blueprint';
import { testGeometry, makeStubCtx, world } from './skin-fixture';
import { testState } from './state-fixture';
import { builtinSkins, userSkinEntries } from '../src/skin-catalog';
import { createSkinRuntime } from '../src/skins-runtime';
import type { HudStore } from '../src/hud/hud-store';
import type { Expedition } from '../src/factory-types';
import { worldFieldWagon } from '../src/layers/profiles/carts';
import { fieldWagonStatus } from '../src/layers/profiles/units';
import { blueprintFieldUnit } from '../src/layers/profiles/skins-blueprint';
import { orbitalUnit } from '../src/layers/profiles/skins-orbital';
import type { RunStatus } from '../src/layers/profiles/units';
import { expeditionStageSummary } from '../src/zeroshot-stages';
import { createSkinRuntime } from '../src/skins-runtime';
import { HudStore } from '../src/hud/hud-store';
import { LoopbackTransport } from '../src/transport';

const baseHooks = { ...AOE_BASE_HOOKS, ...Object.fromEntries(contract.SKIN_HOOK_NAMES.map(n => [n, () => `base:${n}`])) };

test('all built-in skins validate and malformed IDs and hooks are rejected', () => {
  for (const skin of [worldSkin, orbital, blueprint]) {
    const res = contract.validateSkin(skin);
    assert.equal(res.ok, true, `${skin.id} failed validation: ${res.errors.join('; ')}`);
  }
  assert.equal(contract.validateSkin({id: '../bad', name: 'Bad', tokens: worldSkin.tokens}).ok, false);
  assert.equal(contract.validateSkin({id: 'ok', name: 'BadHook', tokens: worldSkin.tokens, hooks: {bogus: () => {}}}).ok, false);
});

test('unimplemented hooks and tokens inherit the base skin', () => {
  const partial = contract.resolveSkin({id: 'mini', name: 'Mini', tokens: {minimap: {bg: '#111'}}, hooks: {drawTree: () => 'custom'}}, worldSkin.tokens, baseHooks);
  assert.equal(partial.hooks.drawTree(testGeometry(makeStubCtx()), {x: 0, y: 0, variant: 0}, 0), 'custom');
  assert.equal(partial.hooks.drawTownCenter(testGeometry(makeStubCtx()), world.compounds[0], 0), 'base:drawTownCenter');
  assert.equal(partial.tokens.minimap.bg, '#111');
  assert.equal(partial.nativeTerrain, undefined, 'a skin that paints its own terrain is never shaded by another');
  assert.equal(contract.resolveSkin(blueprint, worldSkin.tokens, baseHooks).nativeTerrain, 'contours');
  assert.equal(partial.tokens.minimap.viewport, worldSkin.tokens.minimap.viewport);
  assert.equal(partial.tokens.minimap.radarAlert, worldSkin.tokens.minimap.radarAlert);
  assert.equal(partial.tokens.minimap.radarFrame, worldSkin.tokens.minimap.radarFrame);
});

test('the query overrides storage with World as the default and migrates legacy skin IDs', () => {
  const fakeStore = {getItem: () => 'blueprint'};
  assert.equal(contract.pickInitialSkinId('?skin=orbital', fakeStore, ['world', 'orbital', 'blueprint']), 'orbital');
  assert.equal(contract.pickInitialSkinId('?skin=starcraft', fakeStore, ['world', 'orbital', 'blueprint']), 'orbital');
  assert.equal(contract.pickInitialSkinId('', {getItem: () => 'aoe'}, ['world', 'orbital', 'blueprint']), 'world');
  assert.equal(contract.pickInitialSkinId('', fakeStore, ['world', 'orbital', 'blueprint']), 'blueprint');
  assert.equal(contract.pickInitialSkinId('?skin=unknown', null, ['world', 'orbital']), 'world');
});

for (const rawSkin of [orbital, blueprint]) {
  test(`${rawSkin.name} renders every actor, district and ruin level`, () => {
    const ctx = makeStubCtx();
    const g = testGeometry(ctx);
    const resolved = contract.resolveSkin(rawSkin, worldSkin.tokens, baseHooks);
    const H = resolved.hooks;
    H.drawTerrain(g, {tc: {width: 800, height: 600}, tctx: ctx});
    H.drawGroundLayers(g, world, {roadId: null, townId: ''}, 1.5);
    for (const [tx, ty, v] of world.trees) H.drawTree(g, {x: tx, y: ty, variant: v}, 1.5);
    const things: DrawItem[] = [];
    for (const comp of world.compounds) {
      comp.peakZ = 0;
      H.pushTownWalls(g, comp, things, 1.5);
      H.drawTownCenter(g, comp, 1.5);
      assert.ok(comp.peakZ > 0, `${rawSkin.id} must set positive comp.peakZ`);
      comp.rubble.forEach(rb => H.drawRubbleStone(g, rb));
      comp.wildFlora.forEach(fl => H.drawWildFlora(g, fl, 1.5));
      comp.districts.forEach(d => d.subs.forEach(sub => H.drawDistrictStructure(g, {sub, d, townId: comp.townId, isHot: d.idx === 0, ruin: comp.ruin}, 1.5)));
      comp.sites.forEach(site => { H.drawConstructionSite(g, site, comp, 1.5); });
      H.drawCampfire(g, comp.camp, 1.5);
      H.drawBenchLog(g, [[0, 0], [1, 0]], false);
      H.drawRestingFigure(g, comp.camp.seats[0], 1.5);
      H.drawCrewWorker(g, { x: comp.sites[0].x + 1, y: comp.sites[0].y, townId: comp.townId, k: 0, j: 0, wi: 0, member: comp.camp.seats[0].m, comp, site: comp.sites[0], working: true }, 1.5);
      H.drawCrewWorker(g, { x: comp.sites[0].x, y: comp.sites[0].y + 1, townId: comp.townId, k: 0, j: 0, wi: 0, member: comp.camp.seats[0].m, comp, site: comp.sites[0], working: false, motion: { walking: true, transit: false, dx: 0.7, dy: 0.7, stepPhase: 1.8, speedNorm: 0.85, faceX: 1, settle: 0 } }, 1.5);
      H.drawExternalWorker(g, comp.extWorking[0], 1.5);
      H.drawExternalWorker(g, { ...comp.extWorking[0], motion: { walking: true, transit: false, dx: 0.8, dy: 0.6, stepPhase: 2.4, speedNorm: 0.9, faceX: 1, settle: 0 } }, 1.5);
      H.drawExternalWorker(g, { ...comp.extWorking[0], motion: { walking: true, transit: true, dx: -0.7, dy: 0.7, stepPhase: 6.1, speedNorm: 1.05, faceX: -1, settle: 0 } }, 1.5);
      H.drawExternalWorker(g, { ...comp.extWorking[0], motion: { walking: false, transit: false, dx: 0.8, dy: 0.2, stepPhase: 0, speedNorm: 0, faceX: 1, settle: 0.4 } }, 1.5);
      H.drawExternalBenchPad(g, comp.extBench, 1.5);
      H.drawExternalSeated(g, comp.extBench.seats[0], 1.5);
      H.drawEpicMonument(g, comp.epics[0], comp.townId, 1.5);
      H.drawCart(g, comp.carts[0], comp.townId, 1.5);
      H.drawBarn(g, comp.barn, comp.townId, 1.5);
      H.drawCategoryStack(g, comp.yardStacks[0], comp.townId);
      H.drawCrate(g, comp.yardCrates[0], comp.townId);
      H.drawStation(g, comp.stations[0], comp.townId, 1.5);
      H.drawExpeditionTent(g, comp.exps[0], 1.5);
      for (const kind of ['backlogDepot', 'prYard'] as const) {
        if (comp.pipeline[kind]) layerDraw(pipelineLayer, H.layers)(g, { townId: comp.townId, kind, primary: true, pipeline: comp.pipeline }, 1.5);
      }
      H.drawMainHealthAtmosphere(g, comp, 1.5);
      H.drawPipelineCourier(g, { id: 'c1', x: comp.cx + 1, y: comp.cy - 1, dx: 1, dy: 0, kind: 'merge', color: '#fde047', carry: 'orb' }, 1.5);
      H.drawRuinMist(g, comp, 1.5);
      H.drawRuinCrows(g, comp, 1.5);
    }
    things.forEach(it => it.draw());
    H.drawMetaTower(g, world.metas[0], 1.5);
    assert.ok(ctx.calls > 100, `${rawSkin.id} expected real canvas draw calls, got ${ctx.calls}`);
  });
}

// Breaks if a Field Wagon state falls back to a colour-only change in any skin, or if an
// unconfigured run's failure, retry loop or question stops reaching its wagon.
test('every built-in skin draws Field Wagon states with their own shapes, not only colours', () => {
  const base: Expedition = { run: 'wagon', title: 'One-off', step: 'build', crew: [{ step: 'build', graphKind: 'worker', active: true }] };
  const runs: Record<RunStatus, Expedition> = {
    healthy: base,
    repairing: { ...base, health: [{ kind: 'retry-looping', severity: 'warn', label: 'Retrying', detail: '' }] },
    awaiting: { ...base, runDetails: { phase: 'suspended', suspensionReason: 'request', nodes: [], executions: [], complete: true } },
    stalled: { ...base, outcome: 'failed' },
  };
  for (const [status, e] of Object.entries(runs)) assert.equal(fieldWagonStatus(e, expeditionStageSummary(e)), status);
  const painters = { world: worldFieldWagon, orbital: orbitalUnit, blueprint: blueprintFieldUnit };
  for (const [skin, paint] of Object.entries(painters)) {
    const shapes = (Object.keys(runs) as RunStatus[]).map(status => {
      const ctx = makeStubCtx();
      paint(ctx, { run: base, status }, 1.5, false);
      return ctx.calls;
    });
    assert.equal(new Set(shapes).size, shapes.length, `${skin} wagon states differ only in colour: ${shapes}`);
  }
});

test('the catalog preserves bundled skins and accepts only unique, local drop-ins', () => {
  const entries = ['cyber-grid', 'world', 'Bad Name', '.hidden', '../cyber-grid', 'not_js.txt', 'cyber-grid']
    .map(id => ({ id, builtin: false, url: `/user-skins/${id}.js` }));
  entries.push({ id: 'foreign', builtin: false, url: 'https://example.invalid/foreign.js' });
  const users = userSkinEntries(entries);
  assert.deepEqual([...builtinSkins, ...users].map(s => s.id), ['world', 'orbital', 'blueprint', 'cyber-grid']);
  assert.deepEqual(users, [{ id: 'cyber-grid', builtin: false, url: '/user-skins/cyber-grid.js' }]);
});

test('the current loader accepts a namespaced-only custom skin and retains other base layers', async () => {
  const saved = ['document', 'requestAnimationFrame'].map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)] as const);
  Object.defineProperty(globalThis, 'document', { configurable: true, value: { documentElement: {
    classList: { add() {}, remove() {} }, dataset: {}, style: { setProperty() {} },
  } } });
  Object.defineProperty(globalThis, 'requestAnimationFrame', { configurable: true, value: () => 0 });
  try {
    const state = testState();
    const hud = new HudStore(state, new LoopbackTransport(async () => Response.json({})));
    const runtime = createSkinRuntime(state, hud, {
      baseHooks: () => AOE_BASE_HOOKS, fetchSkins: async () => ({ skins: [] }),
      closeMenus() {}, clearTerrainCache() {}, redraw() {},
    });
    const source = `export default { id: 'custom', name: 'Custom', tokens: ${JSON.stringify(worldSkin.tokens)},
      hooks: { layers: { pipeline(g, item, t) { g.ctx.fillText(item.kind, t, 0); } } } };`;
    const skin = await runtime.loadSkinUrl(`data:text/javascript,${encodeURIComponent(source)}`);
    assert.equal(runtime.getActiveSkin(), skin);
    assert.equal(state.activeSkin, skin);
    assert.equal(skin.hooks.layers?.markers, AOE_BASE_HOOKS.layers?.markers);
    const labels: unknown[][] = [];
    const ctx = makeStubCtx();
    ctx.fillText = (...args: unknown[]) => { labels.push(args); };
    const comp = world.compounds[0];
    layerDraw(pipelineLayer, skin.hooks.layers)(testGeometry(ctx), { townId: comp.townId, kind: 'prYard', primary: true, pipeline: comp.pipeline }, 1.25);
    assert.deepEqual(labels, [['prYard', 1.25, 0]]);
  } finally {
    for (const [key, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
  }
});

test('built dist emits drop-in skin contracts, iso-kit, and bundled skins', async () => {
  const expected = ['skin-contract.js', 'iso-kit.js', 'skins/world.js', 'skins/orbital.js', 'skins/blueprint.js'];
  for (const name of expected) {
    const assetUrl = new URL(`../dist/ui/${name}`, import.meta.url);
    assert.ok(existsSync(assetUrl), `missing built asset dist/ui/${name}`);
    assert.ok(readFileSync(assetUrl, 'utf8').length > 50, name);
  }
  const builtContract = await import(new URL('../dist/ui/skin-contract.js', import.meta.url).href);
  const builtKit = await import(new URL('../dist/ui/iso-kit.js', import.meta.url).href);
  assert.equal(typeof builtContract.validateSkin, 'function');
  assert.equal(typeof builtContract.validateBuiltinSkin, 'function');
  assert.equal(typeof builtContract.resolveSkin, 'function');
  assert.equal(typeof builtKit.createIsoKit, 'function');
  const layerIds = layers().map(l => l.id);
  for (const id of ['world', 'orbital', 'blueprint']) {
    const mod = await import(new URL(`../dist/ui/skins/${id}.js`, import.meta.url).href);
    assert.equal(mod.default.id, id);
    assert.equal(builtContract.validateSkin(mod.default).ok, true);
    assert.equal(builtContract.validateBuiltinSkin(mod.default, layerIds).ok, true);
  }
});

test('built-in skins mechanically cover every registered layer and canvas token', () => {
  const layerIds = layers().map(l => l.id);
  assert.ok(layerIds.includes('profiles') && layerIds.includes('markers'));
  for (const skin of [worldSkin, orbital, blueprint]) {
    const res = contract.validateBuiltinSkin(skin, layerIds);
    assert.equal(res.ok, true, `${skin.id} failed built-in skin contract: ${res.errors.join('; ')}`);
  }
  const missingLayer = contract.validateBuiltinSkin({ ...orbital, hooks: { ...orbital.hooks, layers: { collisions: orbital.hooks.layers.collisions } } }, layerIds);
  assert.equal(missingLayer.ok, false);
  assert.ok(missingLayer.errors.some(e => e.includes('hooks.layers.profiles')));
  const missingCanvas = contract.validateBuiltinSkin({ ...orbital, tokens: { ...orbital.tokens, canvas: { floor: '#000' } } }, layerIds);
  assert.equal(missingCanvas.ok, false);
  assert.ok(missingCanvas.errors.some(e => e.includes('Missing canvas token')));
  const missingLighting = contract.validateBuiltinSkin({ ...orbital, tokens: { ...orbital.tokens, lighting: { dusk: '#000' } } }, layerIds);
  assert.equal(missingLighting.ok, false);
  assert.ok(missingLighting.errors.some(e => e.includes('Missing lighting token')));

  const worldResolved = contract.resolveSkin(worldSkin, worldSkin.tokens, AOE_BASE_HOOKS);
  for (const skin of [orbital, blueprint]) {
    const resolved = contract.resolveSkin(skin, worldSkin.tokens, AOE_BASE_HOOKS);
    for (const id of layerIds) {
      assert.equal(typeof resolved.hooks.layers?.[id], 'function', `${skin.id} missing resolved layer painter for ${id}`);
      assert.notEqual(resolved.hooks.layers?.[id], worldResolved.hooks.layers?.[id], `${skin.id} must not silently reuse World painter for ${id}`);
    }
  }
});

test('all built-in skins paint open profile compounds, their run units and hover traces, and markers cleanly', () => {
  const at = '2026-12-11T10:00:00Z';
  const now = Date.parse(at) + 1_000;
  const state = testState();
  state.factories = [{
    factory: 'forge', repoRoot: '/forge', kind: 'factory', active: true,
    settlement: { lastAt: at, totalLoc: 12000, timeline: [{ at, total: 5, totalLoc: 12000 }] },
    graphProfiles: [{
      name: 'ship', graphId: 'g-ship',
      nodes: [
        { name: 'build', kind: 'step', stage: 0 },
        { name: 'verify', kind: 'verifier', stage: 1 },
        { name: 'deliver', kind: 'delivery', stage: 2 },
      ],
      edges: [
        { from: 'build', to: 'verify' },
        { from: 'verify', to: 'deliver' },
        { from: 'verify', to: 'build', loop: true },
      ],
    }],
  }];
  state.expeditions = [{
    run: 'run-1', title: '#42 Ship theme-native factories', attachedTo: 'forge', started: at,
    runDetails: {
      phase: 'running', graphId: 'g-ship', complete: true, issueNumber: '42',
      nodes: state.factories[0].graphProfiles![0].nodes,
      active: [{ node: 'build' }],
      executions: [
        { id: 'e1', node: 'build', instance: 'i1', attempt: 1, startedAt: 10, endedAt: 20, state: 'completed' },
        { id: 'e2', node: 'verify', instance: 'i2', attempt: 1, startedAt: 20, endedAt: 30, state: 'completed', outcome: { status: 'verifier', signals: { verdict: 'rejected' } } },
        { id: 'e3', node: 'build', instance: 'i3', attempt: 1, startedAt: 40, state: 'running' },
      ],
    },
  }];
  state.markers = [{ id: 'deploy-1', kind: 'deploy', repo: '/forge', at, label: 'Deployed', severity: 'ok' }];
  state.world = buildWorld(state, createLayoutCache(), now, null);
  const profile = state.world.compounds[0].profiles![0];

  const worldOnlyPaints = ['#a86448', '#b1a695', '#dfd1b4', '#c58b66', '#e9d8af', '#fffaf0'];
  const palettesBySkin = new Map<string, Set<string>>();
  for (const skin of [worldSkin, orbital, blueprint]) {
    const resolved = contract.resolveSkin(skin, worldSkin.tokens, AOE_BASE_HOOKS);
    state.activeSkin = resolved;
    const seen = new Set<string>();
    for (const [scale, hoverStep] of [[0.85, null], [3.0, 'run'], [3.0, 'verify']] as const) {
      const ctx = makeStubCtx();
      const base = testGeometry(ctx);
      const station: Selection = { kind: 'layer:profile-station', layerId: 'profiles', itemId: profile.key, townId: profile.townId, step: hoverStep ?? undefined };
      state.hovered = hoverStep === 'run' ? { kind: 'expedition', exp: profile.units[0].run } : hoverStep ? station : null;
      Object.assign(state.cam, { w: 1280, h: 720, scale, targetScale: scale, x: 640 - (profile.x - profile.y) * 32 * scale, y: 360 - (profile.x + profile.y) * 16 * scale });
      const env: RenderEnv = { ...base._env, cam: state.cam, state };
      const g = { ...base, cam: state.cam, _env: env, tokens: resolved.tokens };
      const frame = { env, t: 1.5, shown: state.world.compounds };
      const things: DrawItem[] = [];
      drawLayers(g, resolved.hooks.layers, frame, things);
      things.forEach(item => item.draw());
      drawLayers(g, resolved.hooks.layers, frame);
      assert.ok(ctx.calls > 40, `${skin.id} at scale ${scale} should render profile factory + marker geometry (got ${ctx.calls})`);
      ctx.paints.forEach(c => seen.add(c));
    }
    if (skin.id !== 'world') {
      for (const leaked of worldOnlyPaints) {
        assert.equal(seen.has(leaked), false, `${skin.id} leaked World-only paint ${leaked}`);
      }
    }
    palettesBySkin.set(skin.id, seen);
  }
  assert.notDeepEqual([...palettesBySkin.get('orbital')!].sort(), [...palettesBySkin.get('blueprint')!].sort());
});

test('Orbital reduced motion keeps structures and status readable without worker or failure particles', () => {
  const ctx = makeStubCtx();
  const g = testGeometry(ctx);
  const still = { ...g, still: { matches: true }, _env: { ...g._env, reducedMotion: true },
    sparkBurst() { assert.fail('particles must be disabled under reduced motion'); } };
  const H = contract.resolveSkin(orbital, worldSkin.tokens, AOE_BASE_HOOKS).hooks;
  const comp = world.compounds[0];
  H.drawExternalWorker(still, comp.extWorking[0], 1);
  layerDraw(pipelineLayer, H.layers)(still, { townId: comp.townId, kind: 'prYard', primary: true, pipeline: comp.pipeline! }, 1);
  H.drawMainHealthAtmosphere(still, comp, 1);
  assert.ok(ctx.calls > 0, 'static structures and health indicators remain visible');
});

test('createSkinRuntime holds initial readiness until async query skin loads and skips redundant re-applies', async () => {
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  const prevRaf = globalThis.requestAnimationFrame;
  const classes = new Set<string>();
  const styleProps = new Map<string, string>();
  const dataset: Record<string, string> = {};
  const fakeDoc = {
    documentElement: {
      dataset,
      classList: { add: (c: string) => classes.add(c), remove: (c: string) => classes.delete(c) },
      style: { setProperty: (k: string, v: string) => styleProps.set(k, v) },
      offsetHeight: 0,
    },
  };
  let search = '?skin=blueprint';
  const fakeWindow = {
    get location() { return { search, href: `https://zeroshot.sh/world/player/embed.html${search}` }; },
    localStorage: { getItem: () => null, setItem: () => {} },
    history: { replaceState: () => {} },
  };
  Object.assign(globalThis, { window: fakeWindow, document: fakeDoc, requestAnimationFrame: (fn: () => void) => { fn(); return 0; } });
  try {
    const state = testState();
    const hud = { skins: null as unknown, notifySync() {} } as unknown as HudStore;
    let clears = 0;
    let redraws = 0;
    const runtime = createSkinRuntime(state, hud, {
      baseHooks: () => baseHooks,
      fetchSkins: async () => ({ skins: [] }),
      clearTerrainCache: () => { clears++; },
      closeMenus: () => {},
      redraw: () => { redraws++; },
    });

    const initDone = runtime.init();
    assert.equal(runtime.isInitialReady(), false, 'blueprint initial load should hold readiness before first paint');
    const duplicate = runtime.selectSkin('blueprint', false);
    await runtime.whenInitialReady();
    await duplicate;
    await initDone;

    assert.equal(runtime.isInitialReady(), true);
    assert.equal(runtime.getActiveSkin().id, 'blueprint');
    assert.equal(dataset.skin, 'blueprint');
    assert.equal(clears, 1, 'duplicate selectSkin while loading must not apply twice');
    assert.equal(redraws, 1);

    await runtime.selectSkin('blueprint', false);
    assert.equal(clears, 1, 're-selecting the already active skin must not clear terrain cache');
    assert.equal(redraws, 1, 're-selecting the already active skin must not trigger a redundant redraw');

    // Default World skin stays synchronously ready.
    search = '';
    const worldRuntime = createSkinRuntime(testState(), hud, {
      baseHooks: () => baseHooks,
      fetchSkins: async () => ({ skins: [] }),
      clearTerrainCache: () => {},
      closeMenus: () => {},
      redraw: () => {},
    });
    const worldInit = worldRuntime.init();
    assert.equal(worldRuntime.isInitialReady(), true, 'bundled world skin should remain synchronously ready');
    await worldInit;
    assert.equal(worldRuntime.getActiveSkin().id, 'world');
  } finally {
    Object.assign(globalThis, { window: prevWindow, document: prevDocument, requestAnimationFrame: prevRaf });
  }
});
