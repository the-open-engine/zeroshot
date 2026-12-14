import test from 'node:test';
import assert from 'node:assert/strict';
import { lightingStrength, parseLightingMode } from '../src/lighting/mood';
import { frameLighting } from '../src/lighting/pass';
import { createPrefStore, createStore } from '../src/store';
import { createFilterActions } from '../src/filter-actions';
import type { RenderEnv } from '../src/world-types';

const caps = { localActions: false, chat: false, recording: false };
const at = (hour: number) => new Date(2026, 5, 12, hour).getTime();
const clock = { live: true, nowMs: at(12), fraction: 1, endMs: at(12) };

test('lighting controls persist before notification, survive filter clears and respect URL overrides', () => {
  const saved = new Map<string, string>();
  const storage = { getItem: (key: string) => saved.get(key) ?? null, setItem: (key: string, value: string) => { saved.set(key, value); } };
  const prefs = createPrefStore(storage);
  const state = createStore(prefs, caps);
  assert.equal(state.lightingMode, 'day');
  let notifications = 0;
  const actions = createFilterActions(state, prefs, () => {}, () => {
    notifications++;
    assert.equal(createStore(prefs, caps).lightingMode, state.lightingMode);
  });
  for (const mode of ['dusk', 'night', 'auto', 'day'] as const) {
    actions.setLightingMode(mode); actions.setLightingMode(mode); actions.clear();
    assert.equal(state.lightingMode, mode);
  }
  assert.equal(notifications, 4);
  actions.setLightingMode('night');
  assert.equal(createStore(createPrefStore(storage, '?lighting=dusk'), caps).lightingMode, 'dusk');
  assert.equal(createStore(createPrefStore(storage, '?lighting=bad'), caps).lightingMode, 'day');
  assert.equal(parseLightingMode('NIGHT'), 'day');
  assert.equal(createStore(createPrefStore(null), caps).lightingMode, 'day');
});

test('Auto follows local time continuously through dawn, dusk and midnight', () => {
  assert.equal(lightingStrength('auto', clock), 0);
  assert.equal(lightingStrength('auto', { ...clock, nowMs: at(0) }), 1);
  const twilight = lightingStrength('auto', { ...clock, nowMs: at(19) });
  assert.ok(twilight > 0 && twilight < 1);
  for (let hour = 0; hour <= 24; hour++) {
    const before = lightingStrength('auto', { ...clock, nowMs: at(hour) - 1000 });
    const after = lightingStrength('auto', { ...clock, nowMs: at(hour) + 1000 });
    assert.ok(Math.abs(after - before) < 0.001);
  }
  for (const [mode, expected] of [['day', 0], ['dusk', 0.45], ['night', 1]] as const) {
    assert.equal(lightingStrength(mode, { ...clock, nowMs: at(0) }), expected);
  }
});

test('replay Auto is one smooth deterministic cycle, independent of render speed, seeking direction and wall clock', () => {
  const state = createStore(createPrefStore(null, '?lighting=auto'), caps);
  state.lastAt = new Date(at(12)).toISOString(); state.tlLive = false;
  const env = { state, nowMs: at(3) } as RenderEnv;
  let last = 0;
  for (let i = 0; i <= 1000; i++) {
    state.tlFrac = i / 1000;
    const strength = frameLighting(env);
    assert.ok(Math.abs(strength - last) < 0.02, 'multi-year replay cannot flicker between individual nights');
    last = strength;
  }
  state.tlFrac = 0.5;
  assert.equal(frameLighting(env), 1);
  state.tlRecording = true;
  env.nowMs = at(17);
  assert.equal(frameLighting(env), 1, 'video encoding uses the replay clock');
  state.tlFrac = 1; state.tlLive = true;
  assert.equal(frameLighting(env), 0, 'final export frame keeps the replay cycle even at the live endpoint');
  state.tlRecording = false; env.nowMs = at(12);
  assert.equal(frameLighting(env), 0);
});


test('a replay missing snapshot time stays deterministic while live Auto still uses the clock', () => {
  const state = createStore(createPrefStore(null, '?lighting=auto'), caps);
  state.tlLive = false; state.tlFrac = 0.5;
  const env = { state, nowMs: at(3) } as RenderEnv;
  const a = frameLighting(env);
  env.nowMs = at(12);
  assert.equal(frameLighting(env), a);
});

// Dirty folders can be hot without an active worker. They must not turn dormant repos into beacons.
test('light collection follows active work, lit camps and the actual drawing transform without re-drawing hooks', async () => {
  const { collectLightSources } = await import('../src/lighting/sources');
  const state = createStore(createPrefStore(null), caps);
  state.world = { compounds: [{ townId: '0', isWorking: false }, { townId: '1', isWorking: true }] } as typeof state.world;
  const env = { state, canvas: { width: 800, height: 600 }, ctx: {
    globalAlpha: 0.7, getTransform: () => ({ a: 2, b: 0, c: 0, d: 2, e: 100, f: 80 }),
  } } as unknown as RenderEnv;
  let draws = 0;
  const hooks = { drawDistrictStructure: () => draws++, drawCampfire: () => draws++ } as unknown as import('../src/skin-types').SkinHooks;
  const lights: import('../src/lighting/sources').LightSource[] = [];
  const wrapped = collectLightSources(env, hooks, lights, 1);
  const item = { townId: '0', isHot: true, sub: { x: 1, y: 1, tall: 20, rx: 0.3, ry: 0.3 } } as import('../src/skin-types').DistrictItem;
  const g = {} as import('../src/skin-geometry').SkinGeometry;
  wrapped.drawDistrictStructure(g, item, 0);
  assert.equal(lights.length, 0, 'uncommitted files alone cannot illuminate idle settlements');
  wrapped.drawDistrictStructure(g, { ...item, townId: '1' }, 0);
  assert.equal(lights.length, 1);
  assert.deepEqual([lights[0].x, lights[0].y, lights[0].alpha], [100, 124, 0.7], 'lights follow camera/roof transforms and cutaway opacity');
  const camp = { x: 1, y: 1, lit: false } as import('../src/layout/types').Camp;
  wrapped.drawCampfire(g, camp, 0);
  assert.equal(lights.length, 1, 'unlit camps stay dark');
  wrapped.drawCampfire(g, { ...camp, lit: true }, 0);
  assert.equal(lights.length, 2);
  assert.equal(draws, 4, 'custom hooks are called once per item');
  assert.equal(collectLightSources(env, hooks, [], 0), hooks, 'Day has no collection work');
});
