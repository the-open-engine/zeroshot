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
  const texts: { value: string; x: number; y: number }[] = [];
  // A map and text are the only drawing operations in a default replay.
  const ctx = {
    save() {}, restore() {}, setTransform() {}, drawImage() {},
    fillText(value: string, x: number, y: number) { texts.push({ value, x, y }); },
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
