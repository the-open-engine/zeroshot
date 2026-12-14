import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { drawLayers } from '../src/layers/runtime';
import { AOE_BASE_HOOKS } from '../src/render-frame';
import { resolveSkin, validateSkin } from '../src/skin-contract';
import type { SkinHooks } from '../src/skin-types';
import type { DrawItem, RenderEnv } from '../src/world-types';
import worldSkin from '../src/skins/world';
import { testState } from './state-fixture';
import { makeStubCtx, testGeometry } from './skin-fixture';

function scene() {
  const fixture = JSON.parse(readFileSync(new URL('./fixtures/agent-collisions.json', import.meta.url), 'utf8'));
  const state = Object.assign(testState(), fixture);
  const at = Date.parse(fixture.at);
  state.markers = [{ id: 'legacy-marker', kind: 'deploy', repo: state.factories[0].repoRoot, at: fixture.at }];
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
  function paint(hooks: Partial<SkinHooks>, baseHooks = AOE_BASE_HOOKS) {
    const skin = { ...worldSkin, id: 'legacy', hooks };
    assert.deepEqual(validateSkin(skin), { ok: true, errors: [] });
    const resolved = resolveSkin(skin, worldSkin.tokens, baseHooks);
    const frame = { env, t: 1.25, shown: state.world.compounds };
    const things: DrawItem[] = [];
    drawLayers(g, resolved.hooks.layers, frame, things);
    things.forEach(item => item.draw());
    drawLayers(g, resolved.hooks.layers, frame);
    return resolved;
  }
  return { paint, ctx, g, state };
}

test('previously valid marker skins validate, resolve and paint through layers', () => {
  const { paint, g } = scene();
  const calls: string[] = [];
  paint({
    drawMarker(geometry, item, t) { assert.equal(geometry, g); assert.equal(item.marker.id, 'legacy-marker'); assert.equal(t, 1.25); calls.push('marker'); },
  });
  assert.deepEqual(calls.sort(), ['marker']);
});

const sockets = { drawBacklogDepot: 'backlogDepot', drawPrYard: 'prYard' } as const;
test('advertised pipeline overrides receive their socket exactly once', () => {
  const { paint, g, state } = scene();
  const comp = state.world.compounds[0], calls: string[] = [];
  paint(Object.fromEntries(Object.entries(sockets).map(([hook, socket]) => [hook, (geometry: typeof g, item: unknown, townId: string, t: number) => {
    assert.equal(geometry, g); assert.equal(item, comp.pipeline[socket]);
    assert.equal(townId, comp.townId); assert.equal(t, 1.25); calls.push(hook);
  }])));
  assert.deepEqual(calls.sort(), Object.keys(sockets).sort());
});

test('explicit namespaces win, legacy overrides beat inherited namespaces, and omitted overrides inherit', () => {
  const { paint } = scene();
  let inherited = 0, legacy = 0, explicit = 0;
  const base = { ...AOE_BASE_HOOKS, layers: { pipeline: () => { inherited++; } } };
  paint({}, base); assert.equal(inherited, 2);
  paint({ drawPrYard() { legacy++; } }, base);
  assert.equal(inherited, 2); assert.equal(legacy, 1);
  paint({ drawPrYard() { legacy++; }, layers: { pipeline: () => { explicit++; } } }, base);
  assert.equal(legacy, 1); assert.equal(explicit, 2);
  for (const [id, alias] of [['markers', 'drawMarker']]) {
    let calls = 0;
    paint({ [alias]: () => assert.fail('explicit namespace takes precedence'), layers: { [id]: () => { calls++; } } });
    assert.equal(calls, 1);
  }
});
