import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { drawLayers, layerDraw, worldLayers } from '../src/layers/runtime';
import { layers } from '../src/layers/registry';
import { AOE_BASE_HOOKS } from '../src/render-frame';
import { resolveSkin, validateSkin } from '../src/skin-contract';
import type { SkinHooks } from '../src/skin-types';
import type { DrawItem, RenderEnv } from '../src/world-types';
import worldSkin from '../src/skins/world';
import orbital from '../src/skins/orbital';
import blueprint from '../src/skins/blueprint';
import { testState } from './state-fixture';
import { makeStubCtx, testGeometry } from './skin-fixture';

function scene() {
  const fixture = JSON.parse(readFileSync(new URL('./fixtures/agent-collisions.json', import.meta.url), 'utf8'));
  const state = Object.assign(testState(), fixture);
  const at = Date.parse(fixture.at);
  state.markers = [{ id: 'test-marker', kind: 'deploy', repo: state.factories[0].repoRoot, at: fixture.at }];
  state.factories[0].pipeline = {
    state: 'ready', mainCi: 'passing',
    backlog: { total: 1, items: [{ number: 10, title: 'Backlog' }] },
    pullRequests: [{ number: 11, title: 'PR', branch: 'feature', ci: 'passing' }],
    mergeQueue: [{ position: 1, state: 'AWAITING_CHECKS', prNumber: 11 }],
    release: { tag: 'v1', publishedAt: fixture.at },
    recentFailures: [{ id: 'failure', title: 'Failure', kind: 'run', atMs: at - 1000, ageHours: 0 }],
  };
  state.world = buildWorld(state, createLayoutCache(), at, null);
  const ctx = makeStubCtx(), base = testGeometry(ctx);
  const env: RenderEnv = { ...base._env, state };
  const g = { ...base, _env: env };
  function paint(hooks: Partial<SkinHooks>, baseHooks: Partial<SkinHooks> = AOE_BASE_HOOKS) {
    const skin = { ...worldSkin, id: 'custom', hooks };
    assert.deepEqual(validateSkin(skin), { ok: true, errors: [] });
    const resolved = resolveSkin(skin, worldSkin.tokens, baseHooks);
    const frame = { env, t: 1.25, shown: state.world.compounds };
    const things: DrawItem[] = [];
    drawLayers(g, resolved.hooks.layers, frame, things);
    things.sort((a, b) => a.d - b.d).forEach(item => item.draw());
    drawLayers(g, resolved.hooks.layers, frame);
    return resolved;
  }
  return { paint, ctx, g, state };
}

for (const skin of [worldSkin, orbital, blueprint]) {
  test(`${skin.id} dispatches every layer item exactly once with its geometry and time`, () => {
    const { paint, g, state } = scene();
    const expected = worldLayers(state.world).flatMap(({ layer, items }) => items.map(item => ({ layer, item })));
    assert.equal(expected.filter(e => e.layer.id === 'markers').length, 1);
    assert.equal(expected.filter(e => e.layer.id === 'pipeline').length, 2);
    const calls: unknown[] = [];
    const hooks = Object.fromEntries(layers().map(layer => [layer.id, (geometry: typeof g, item: unknown, t: number) => {
      assert.equal(geometry, g);
      assert.equal(t, 1.25);
      assert.ok(expected.some(e => e.layer.id === layer.id && e.item === item));
      calls.push(item);
    }]));
    const base = resolveSkin(skin, worldSkin.tokens, AOE_BASE_HOOKS).hooks;
    paint({ layers: hooks }, base);
    assert.equal(calls.length, expected.length);
    for (const { item } of expected) assert.equal(calls.filter(c => c === item).length, 1);
    const sorted = expected.filter(e => e.layer.depth).sort((a, b) => a.layer.depth!(a.item) - b.layer.depth!(b.item));
    assert.deepEqual(calls.slice(0, sorted.length), sorted.map(e => e.item));
  });
}

test('namespace overrides win while omitted layers inherit and missing namespaces use feature defaults', () => {
  const { paint, ctx } = scene();
  let inherited = 0, explicit = 0, markers = 0;
  const inheritedPipeline = () => { inherited++; };
  const base = { ...AOE_BASE_HOOKS, layers: { pipeline: inheritedPipeline, markers: () => { markers++; } } };
  const inheritedSkin = paint({}, base);
  assert.equal(inheritedSkin.hooks.layers?.pipeline, inheritedPipeline);
  assert.equal(inherited, 2);
  const overrides = { pipeline: () => { explicit++; } };
  const resolved = paint({ layers: overrides }, base);
  assert.equal(resolved.hooks.layers?.pipeline, overrides.pipeline);
  assert.equal(inherited, 2);
  assert.equal(explicit, 2);
  assert.equal(markers, 2);
  assert.ok(Object.isFrozen(resolved.hooks.layers));
  assert.deepEqual(Object.keys(overrides), ['pipeline'], 'resolution leaves the supplied namespace unchanged');
  const before = ctx.calls;
  const defaults = paint({}, { ...AOE_BASE_HOOKS, layers: {} });
  for (const layer of layers()) assert.equal(layerDraw(layer, defaults.hooks.layers), layer.draw, layer.id);
  assert.ok(ctx.calls > before, 'omitted hooks still draw through each feature default');
});

test('World base exposes every feature default through its namespace', () => {
  const resolved = resolveSkin(worldSkin, worldSkin.tokens, AOE_BASE_HOOKS);
  for (const layer of layers()) assert.equal(resolved.hooks.layers?.[layer.id], layer.draw, layer.id);
});

for (const name of ['drawMarker', 'drawCollision', 'drawBacklogDepot', 'drawPrYard']) {
  test(`removed flat hook ${name} fails validation and is absent from built-in and resolved hooks`, () => {
    const result = validateSkin({ ...worldSkin, id: 'flat', hooks: { [name]: () => {} } });
    assert.equal(result.ok, false);
    assert.ok(result.errors.includes(`Unknown skin hook: ${name}`));
    for (const skin of [worldSkin, orbital, blueprint]) {
      assert.equal(name in skin.hooks, false, skin.id);
      assert.equal(name in resolveSkin(skin, worldSkin.tokens, AOE_BASE_HOOKS).hooks, false, skin.id);
    }
  });
}
