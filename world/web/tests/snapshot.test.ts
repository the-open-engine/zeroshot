import { townIdOf } from '../src/repository-bindings';
import assert from 'node:assert/strict';
import test from 'node:test';
import { drawCaptureLabels, recTokens } from '../src/capture-labels';
import { compositeSnapshot, isSnapshotShortcut, snapshotName, snapshotScope, snapshotSize } from '../src/snapshot-composite';
import { createPngSnapshot } from '../src/png-snapshot';
import { createPrefStore, createStore } from '../src/store';
import { testState } from './state-fixture';
import type { Compound, MetaTower, PlacedLabel, World } from '../src/world-types';

test('PNG uses twice native density without changing the framing and rejects unsafe allocations', () => {
  assert.deepEqual(snapshotSize(801, 600, 1), { width: 1602, height: 1200, dpr: 2 });
  assert.deepEqual(snapshotSize(801, 600, 2), { width: 3204, height: 2400, dpr: 4 });
  assert.deepEqual(snapshotSize(801, 600, 1.5), { width: 2403, height: 1800, dpr: 3 });
  for (const [w, h, dpr] of [[0, 40, 1], [NaN, 40, 1], [10000, 10000, 2], [100, 100, Infinity]]) {
    assert.throws(() => snapshotSize(w, h, dpr), /too large/);
  }
  assert.equal(snapshotName('../../My repo 🐦', '2026-12-09'), 'zeroshot-world-my-repo-2026-12-09.png');
  assert.equal(snapshotName('日本語', '2026-12-09'), 'zeroshot-world-world-2026-12-09.png');
});

test('PNG shares structured label painters and custom recording colors, with an opt-in stamp', () => {
  const state = testState(), tokens = { ...recTokens(state), townInk: '#123456', dirInk: '#abcdef' };
  const text: { value: string; ink: string }[] = [], transforms: number[][] = [];
  const ctx = new Proxy({ fillStyle: '', measureText: (s: string) => ({ width: s.length * 6 }),
    fillText(value: string) { text.push({ value, ink: this.fillStyle }); },
    setTransform(...args: number[]) { transforms.push(args); },
  }, { get: (target, key) => Reflect.get(target, key) ?? (() => {}) }) as unknown as CanvasRenderingContext2D;
  const labels = [
    { x: 100, y: 50, rec: { kind: 'town', title: 'Repo', sub: 'main', isFac: true, age: '2d' } },
    { x: 200, y: 80, rec: { kind: 'dir', title: 'src/' } },
    { x: 250, y: 90, rec: { kind: 'badge', title: 'Codex' } },
    { x: 1, y: 1, html: '<button>HUD</button>' },
  ] as PlacedLabel[];
  const overlay = { width: 1600, height: 1000, dpr: 2, tokens, labels };
  compositeSnapshot(ctx, overlay);
  assert.deepEqual(transforms, [[2, 0, 0, 2, 0, 0]]);
  assert.deepEqual(text.map(t => t.value), ['Repo', 'main', '2d', 'src/', 'Codex']);
  assert.equal(text[0].ink, tokens.townInk); assert.equal(text[3].ink, tokens.dirInk);
  compositeSnapshot(ctx, { ...overlay, stamp: 'Repo · 2026-12-09' });
  assert.deepEqual(text.at(-1), { value: 'Repo · 2026-12-09', ink: tokens.dirInk });
});

test('exported repository and agent labels center text without status dots or empty gutters', () => {
  const centers: number[] = [];
  const ctx = new Proxy({
    measureText: (value: string) => ({ width: value.length * 6 }),
    fillText(value: string, x: number) { centers.push(x + this.measureText(value).width / 2); },
    arc() { assert.fail('Unexpected dot in a text caption'); },
  }, { get: (target, key) => Reflect.get(target, key) ?? (() => {}) }) as unknown as CanvasRenderingContext2D;
  drawCaptureLabels(ctx, [
    { x: 90, y: 50, w: 60, h: 20, rec: { kind: 'town', title: 'Repo' } },
    { x: 160, y: 50, w: 60, h: 20, rec: { kind: 'town', title: 'Archive', isRuin: true } },
    { x: 240, y: 50, w: 60, h: 20, rec: { kind: 'badge', title: 'editing' } },
  ], recTokens(testState()));
  assert.deepEqual(centers, [90, 160, 240]);
});

test('capture preference reloads and capability/loading/recording gates are shared', async () => {
  const saved = new Map<string, string>();
  const prefs = createPrefStore({ getItem: k => saved.get(k) ?? null, setItem: (k, v) => { saved.set(k, v); } });
  const state = testState();
  const capture = createPngSnapshot(state, prefs, { paint: () => assert.fail(), closeMenus: () => assert.fail(), changed() {} });
  capture.setStamp(true);
  assert.equal(createStore(prefs, state.capabilities).snapshotStamp, true);
  assert.equal(capture.available(), false); await capture.capture();
  state.loading = false; state.world = {} as NonNullable<typeof state.world>;
  assert.equal(capture.available(), true);
  for (const field of ['tlRecording', 'snapshotBusy'] as const) {
    state[field] = true; assert.equal(capture.available(), false); await capture.capture(); state[field] = false;
  }
  state.capabilities.recording = false; assert.equal(capture.available(), false); await capture.capture();
  capture.setStamp(false); assert.equal(createStore(prefs, state.capabilities).snapshotStamp, false);
});

test('snapshot shortcuts accept both platforms while leaving text input, Alt and unmodified Save alone', () => {
  const key = { key: 'S', metaKey: true, ctrlKey: false, shiftKey: true, altKey: false };
  assert.equal(isSnapshotShortcut(key), true);
  assert.equal(isSnapshotShortcut({ ...key, metaKey: false, ctrlKey: true, key: 's' }), true);
  assert.equal(isSnapshotShortcut(key, true), false);
  for (const change of [{ altKey: true }, { shiftKey: false }, { metaKey: false }, { key: 'k' }]) assert.equal(isSnapshotShortcut({ ...key, ...change }), false);
});


test('PNG scope follows visible rendered repositories regardless of selection, filtering, or panning', () => {
  const state = testState();
  state.cam = { ...state.cam, w: 800, h: 600, x: 400, y: 300, scale: 1 };
  state.factories = [{ factory: 'alpha' }, { factory: 'beta' }];
  const near = { x1: -1, x2: 1, y1: -1, y2: 1 };
  const far = { x1: 999, x2: 1001, y1: 999, y2: 1001 };
  const alpha = { f: state.factories[0], bounds: near } as Compound;
  const beta = { f: state.factories[1], bounds: far } as Compound;
  state.world = { compounds: [alpha, beta], freeNodes: [], metas: [] } as unknown as World;
  assert.equal(state.focusTownId, '');
  assert.equal(snapshotScope(state), 'alpha', 'only alpha is in the captured viewport');
  state.focusTownId = townIdOf(state.factories[0]);
  assert.equal(snapshotScope(state), 'alpha', 'selecting alpha changes nothing');
  state.cam.y -= 32000;
  assert.equal(snapshotScope(state), 'beta', 'panning away from selected alpha names beta');
  state.cam.y += 32000;
  beta.bounds = near;
  assert.equal(snapshotScope(state), 'world', 'multiple visible repositories remain a world view even with alpha selected');
  state.world.compounds = [beta];
  assert.equal(snapshotScope(state), 'beta', 'filtered repositories are absent from the rendered world');
  state.world.compounds = [];
  assert.equal(snapshotScope(state), 'world', 'an empty view has no repository scope');
  state.world.freeNodes = [{ repo: { name: 'expedition-repo' }, bounds: near }] as World['freeNodes'];
  assert.equal(snapshotScope(state), 'expedition-repo');
  state.world.freeNodes = [];
  state.world.metas = [{ f: { factory: 'orchestrator' }, bounds: near, visible: true }] as MetaTower[];
  assert.equal(snapshotScope(state), 'orchestrator');
  state.world.metas[0].visible = false;
  assert.equal(snapshotScope(state), 'world');
});
