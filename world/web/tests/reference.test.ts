import assert from 'node:assert/strict';
import test from 'node:test';
import { districtRoleFromArch } from '../src/skin-contract';
import { roadTypeLabel } from '../src/road-relations';
import { townMaturity } from '../src/math';
import { HARNESS_STYLE } from './harness-fixture';
import { LEGEND_DISTRICTS, legendHarnesses, LEGEND_ROADS, SHORTCUT_GROUPS, isReferenceShortcut, shortcutGroups } from '../src/reference-data';
import { referenceCompound, referenceDistrict, referenceRoad } from '../src/reference-fixtures';

const event = { key: '?', metaKey: false, ctrlKey: false, altKey: false, repeat: false, isComposing: false };
test('help shortcut permits shifted ? but leaves typing, composition and modified/repeated keys alone', () => {
  assert.equal(isReferenceShortcut(event, false), true);
  assert.equal(isReferenceShortcut(event, true), false);
  assert.equal(isReferenceShortcut({ ...event, key: '/' }, false), false);
  for (const flag of ['metaKey', 'ctrlKey', 'altKey', 'repeat', 'isComposing'] as const) {
    assert.equal(isReferenceShortcut({ ...event, [flag]: true }, false), false, flag);
  }
});

test('legend samples use actual district archetypes and cover every role', () => {
  const roles = new Set<string>();
  for (const row of LEGEND_DISTRICTS) {
    const district = referenceDistrict(row.name);
    const expected = row.arch === 'general' ? 'general' : districtRoleFromArch(row.arch);
    assert.equal(districtRoleFromArch(district.arch), expected, row.label);
    assert.equal(district.subs.length, 1, 'sample contains one real module');
    roles.add(expected);
  }
  assert.deepEqual([...roles].sort(), ['core', 'data', 'docs', 'general', 'infra', 'protocol', 'tests', 'ui']);
});

test('settlement maturity and road swatches agree with live geometry and inspector labels', () => {
  for (const loc of [400, 18000, 150000]) {
    assert.equal(referenceCompound(loc).maturity, townMaturity(loc));
    assert.equal(referenceCompound(loc).snap.totalLoc, loc);
  }
  for (const row of LEGEND_ROADS) assert.equal(row.label, roadTypeLabel(referenceRoad(row.grade).r));
  assert.equal(referenceRoad(3).kind, 'submodule', 'submodule swatch must draw the causeway, not an ordinary road');
  assert.deepEqual(legendHarnesses().map(h => h.id).sort(), Object.keys(HARNESS_STYLE).sort());
  for (const h of legendHarnesses()) assert.equal(h.color, HARNESS_STYLE[h.id].color);
});

test('help lists only shortcuts the host grants, so a hosted viewer never advertises agents or recording', () => {
  const keys = (caps: { recording: boolean }) => shortcutGroups(caps).flatMap(group => group.rows.map(([key]) => key));
  const hosted = keys({ recording: false });
  assert.ok(!hosted.includes('N') && !hosted.includes('R'));
  assert.ok(hosted.includes('Space') && hosted.includes('?'));
  assert.deepEqual(keys({ recording: true }), SHORTCUT_GROUPS.flatMap(group => group.rows.map(([key]) => key)));
});

test('help and legend copy name no existing game', () => {
  const rows = SHORTCUT_GROUPS.flatMap(group => [...group.rows]);
  assert.doesNotMatch(JSON.stringify([LEGEND_DISTRICTS, rows]), /AoE|StarCraft|collision/i);
});

test('custom preview hooks receive isolated geometry and failed hooks fall back to the skin palette', async () => {
  const { paintReferenceSample } = await import('../src/reference-preview');
  const { resolveSkin } = await import('../src/skin-contract');
  const { default: world } = await import('../src/skins/world');
  const { makeStubCtx } = await import('./skin-fixture');
  const { testState } = await import('./state-fixture');
  const ctx = makeStubCtx();
  const canvas = { dataset: {}, getContext: () => ctx } as unknown as HTMLCanvasElement;
  const state = testState();
  const camera = { ...state.cam };
  const priorWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  Object.defineProperty(globalThis, 'window', { configurable: true, value: { devicePixelRatio: 1 } });
  try {
    let calls = 0;
    const skin = resolveSkin({ id: 'custom', name: 'Custom', tokens: { districtRoofs: ['#123456'] }, hooks: {
      drawDistrictStructure(g) {
        calls++;
        assert.notEqual(g.cam, state.cam);
        throw new Error('Live world required');
      },
    } }, world.tokens, {});
    paintReferenceSample(canvas, skin as import('../src/skin-types').ResolvedSkin, state, { name: 'web' });
    assert.equal(calls, 1);
    assert.equal(canvas.dataset.previewFallback, 'true');
    assert.equal(ctx.fillStyle, '#123456');
    assert.deepEqual(state.cam, camera);
  } finally {
    if (priorWindow) Object.defineProperty(globalThis, 'window', priorWindow);
    else Reflect.deleteProperty(globalThis, 'window');
  }
});

test('harness specimens share live renderer normalization and fallback metadata', async () => {
  const { drawReferenceHarness } = await import('../src/reference-actors');
  const { harnessMeta } = await import('../src/format');
  for (const harness of ['codex', 'Codex', 'CLAUDE', 'UnknownHarness', '']) {
    let metadata: unknown;
    const skin = { hooks: { drawExternalWorker: (_g: unknown, item: { hs: unknown }) => { metadata = item.hs; } } };
    drawReferenceHarness({} as import('../src/skin-geometry').SkinGeometry, skin as unknown as import('../src/skin-types').ResolvedSkin, harness);
    assert.deepEqual(metadata, harnessMeta({ harness }), harness);
  }
});

test('pipeline previews use namespaced overrides and built-in painters without palette fallback', async () => {
  const { paintReferenceSample } = await import('../src/reference-preview');
  const { resolveSkin } = await import('../src/skin-contract');
  const { AOE_BASE_HOOKS } = await import('../src/render-frame');
  const { default: world } = await import('../src/skins/world');
  const { default: orbital } = await import('../src/skins/orbital');
  const { default: blueprint } = await import('../src/skins/blueprint');
  const { makeStubCtx } = await import('./skin-fixture');
  const { testState } = await import('./state-fixture');
  const state = testState(), camera = { ...state.cam };
  const ctx = makeStubCtx();
  const canvas = { dataset: {}, getContext: () => ctx } as unknown as HTMLCanvasElement;
  const saved = ['window', 'OffscreenCanvas'].map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)] as const);
  Object.defineProperty(globalThis, 'window', { configurable: true, value: { devicePixelRatio: 1 } });
  Object.defineProperty(globalThis, 'OffscreenCanvas', { configurable: true, value: class {
    constructor(public width: number, public height: number) {}
    getContext() { return makeStubCtx(); }
  } });
  try {
    const calls: string[] = [];
    const custom = resolveSkin({ id: 'custom', hooks: { layers: { pipeline(g, item: import('../src/layers/pipeline/layer').PipelineItem, t) {
      assert.equal(g.ctx, ctx);
      assert.notEqual(g.cam, state.cam);
      assert.equal(g._env.reducedMotion, true);
      assert.equal(t, 0);
      assert.equal(item.townId, referenceCompound(18000).townId);
      assert.ok(item.kind);
      assert.deepEqual([item.pipeline[item.kind]!.x, item.pipeline[item.kind]!.y], [0, 0]);
      calls.push(item.kind);
    } } } }, world.tokens, AOE_BASE_HOOKS);
    const skins = [custom, ...[world, orbital, blueprint].map(skin => resolveSkin(skin, world.tokens, AOE_BASE_HOOKS)),
      resolveSkin(world, world.tokens, { ...AOE_BASE_HOOKS, layers: {} })];
    for (const skin of skins) for (const landmark of ['backlog', 'pr'] as const) {
      const before = ctx.calls;
      paintReferenceSample(canvas, skin, state, { landmark });
      assert.equal(canvas.dataset.previewFallback, 'false', `${skin.id} ${landmark}`);
      if (skin !== custom) assert.ok(ctx.calls - before > 10, `${skin.id} ${landmark} must paint geometry`);
    }
    assert.deepEqual(calls, ['backlogDepot', 'prYard']);
    assert.deepEqual(state.cam, camera);
  } finally {
    for (const [key, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
  }
});
