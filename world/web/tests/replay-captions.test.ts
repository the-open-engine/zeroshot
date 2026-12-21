import assert from 'node:assert/strict';
import test from 'node:test';
import { compositeRecorderFrame } from '../src/recorder.js';
import { resolveRenderHud } from '../src/render-spec.js';
import { videoExclusionBoxes } from '../src/timelapse-hud.js';
import { testState } from './state-fixture.js';

function recording(w: number, h: number) {
  const state = testState();
  state.factories = [{ factory: 'example', settlement: { timeline: [
    { at: '2021-12-31T23:59:00Z', total: 1 }, { at: '2026-01-01T00:01:00Z', total: 2 },
  ] } }];
  state.lastAt = '2026-01-01T00:01:00Z';
  state.cam.w = w;
  state.cam.h = h;
  state.tlLive = false;
  state.tlRecording = true;
  state.shot = { subjects: new Set(), gliding: false };
  const canvas = { width: w, height: h } as HTMLCanvasElement;
  const texts: { value: string; x: number; y: number; color: string }[] = [];
  // A map and text are the only drawing operations in a default replay.
  const ctx = {
    save() {}, restore() {}, setTransform() {}, drawImage() {},
    measureText(value: string) { return { width: value.length * 17 }; },
    fillText(value: string, x: number, y: number) { texts.push({ value, x, y, color: String(ctx.fillStyle) }); },
  } as unknown as CanvasRenderingContext2D;
  function frame(frac: number) {
    state.tlFrac = frac;
    state.shot!.opening = frac === 0 ? 1 : 0;
    state.shot!.ending = frac === 1 ? 1 : 0;
    texts.length = 0;
    compositeRecorderFrame({ canvas, ctx }, canvas, state);
    return { texts: [...texts], boxes: videoExclusionBoxes(ctx, state, state.cam) };
  }
  return { state, frame };
}

test('browser and CLI clips show one stable month and year through the final hold', () => {
  for (const [w, h] of [[1080, 1080], [1920, 1080], [1080, 1920]]) {
    const { state, frame } = recording(w, h);
    for (const hud of [undefined, resolveRenderHud({ summary: true, watermark: '' })]) {
      state.shot!.hud = hud;
      const start = frame(0);
      const end = frame(1);
      assert.deepEqual(start.texts.map(t => t.value), ['Dec 2021']);
      assert.deepEqual(end.texts.map(t => t.value), ['Jan 2026']);
      assert.equal(end.texts[0].x, start.texts[0].x);
      assert.equal(end.texts[0].y, start.texts[0].y);
      for (const { texts, boxes } of [start, frame(0.5), end]) {
        assert.equal(boxes.length, 1);
        const box = boxes[0];
        assert.ok(box.x - box.w / 2 > w * .75 && box.y - box.h / 2 > h * .85);
        assert.ok(box.x + box.w / 2 < w && box.y + box.h / 2 < h);
        assert.equal(texts[0].x, box.x + box.w / 2);
        assert.equal(texts[0].y, box.y);
      }
    }
  }
});

test('an explicit title and closing credit are separate from the date', () => {
  const { state, frame } = recording(1080, 1080);
  state.shot!.hud = resolveRenderHud({ summary: true, title: 'Example', watermark: 'Credit' });
  assert.deepEqual(frame(0).texts.map(t => t.value), ['Dec 2021', 'Example']);
  const { texts, boxes } = frame(1);
  assert.deepEqual(texts.map(t => t.value), ['Jan 2026', 'Example', 'Credit']);
  assert.ok(boxes[2].x + boxes[2].w / 2 < boxes[0].x - boxes[0].w / 2);
  state.shot!.hud.date = false;
  assert.deepEqual(frame(1).texts.map(t => t.value), ['Example', 'Credit']);
});

test('version captions reserve space, pulse once and keep the date anchored', () => {
  const { state, frame } = recording(1080, 1080);
  const frameMs = Array.from({ length: 120 }, (_, i) => i * 100);
  state.shot!.hud = resolveRenderHud({ summary: true, watermark: 'Credit', versions: [
    { at: 1000, label: 'v2.0.0-alpha.1' }, { at: 4200, label: 'v2.0.0-alpha.2' },
  ] });
  const capture = (n: number) => {
    state.tlClock = { kind: 'frames', frameMs, fps: 10, frame: n };
    return frame(n / 119);
  };
  const before = capture(9);
  assert.equal(before.texts.length, 1);
  const first = capture(10);
  assert.equal(first.texts[1].value, 'v2.0.0-alpha.1');
  assert.equal(first.texts[0].x, before.texts[0].x);
  assert.equal(first.texts[1].y, first.texts[0].y);
  assert.ok(first.boxes[0].w > before.boxes[0].w);
  assert.notEqual(first.texts[1].color, capture(18).texts[1].color);
  const last = capture(119);
  assert.equal(last.texts[1].value, 'v2.0.0-alpha.2');
  assert.ok(last.boxes[1].x + last.boxes[1].w / 2 < last.boxes[0].x - last.boxes[0].w / 2);
  state.shot!.hud.date = false;
  assert.deepEqual(capture(119).texts.map(t => t.value), ['Credit']);
});

test('dense releases wait for the end hold, and multi-repository maps stay date-only', () => {
  const { state, frame } = recording(1440, 1080);
  const frameMs = Array.from({ length: 100 }, (_, i) => Math.min(i, 80) * 100);
  state.shot!.hud = resolveRenderHud({ summary: true, watermark: '', versions: [
    { at: 1000, label: 'v1.0.0' }, { at: 1120, label: 'v1.0.1' }, { at: 1150, label: 'v1.0.2' },
  ] });
  for (const n of [10, 12, 79, 80, 99]) {
    state.tlClock = { kind: 'frames', frameMs, fps: 10, frame: n };
    const drawn = frame(n / 99);
    if (n < 80) assert.equal(drawn.texts.length, 1);
    else assert.equal(drawn.texts[1].value, 'v1.0.2');
  }
  state.factories.push({ ...state.factories[0], factory: 'other' });
  assert.equal(frame(1).texts.length, 1);
});

test('tags crossed within a frame trigger the fallback, but tags before a trim do not', () => {
  const { state, frame } = recording(1080, 1080);
  state.shot!.hud = resolveRenderHud({ summary: true, watermark: '', versions: [
    { at: 1010, label: 'v1.0.0' }, { at: 1020, label: 'v1.0.1' }, { at: 5000, label: 'v2.0.0' },
  ] });
  const full = Array.from({ length: 100 }, (_, i) => Math.min(i, 80) * 100);
  const trimmed = full.slice(12);
  const capture = (frameMs: number[], n: number) => {
    state.tlClock = { kind: 'frames', frameMs, fps: 10, frame: n };
    return frame(n / (frameMs.length - 1)).texts;
  };
  assert.equal(capture(full, 11).length, 1);
  assert.equal(capture(full, 50).length, 1);
  assert.equal(capture(full, 80)[1].value, 'v2.0.0');
  assert.equal(capture(trimmed, 0)[1].value, 'v1.0.1');
  assert.equal(capture(trimmed, 38)[1].value, 'v2.0.0');
});
