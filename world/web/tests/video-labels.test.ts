import assert from 'node:assert/strict';
import test from 'node:test';
import { drawCaptureLabels, recTokens, videoLabelBox } from '../src/capture-labels';
import { exportSize } from '../src/export-plan';
import { placeLabelBoxes } from '../src/labels';
import { placeVideoFolder } from '../src/video-label-placement';
import { testState } from './state-fixture';

test('recorded labels keep their original type, colors and spacing at both export densities', () => {
  const scales: number[] = [];
  const text: { value: string; font: string; ink: string }[] = [];
  const ctx = new Proxy({
    font: '', fillStyle: '',
    measureText: (value: string) => ({ width: value.length * 6 }),
    scale(x: number, y: number) { assert.equal(x, y); scales.push(x); },
    fillText(value: string) { text.push({ value, font: this.font, ink: this.fillStyle }); },
  }, { get: (target, key) => Reflect.get(target, key) ?? (() => {}) }) as unknown as CanvasRenderingContext2D;
  const captions = [
    { kind: 'town', title: 'demo', sub: '42k' },
    { kind: 'dir', title: 'lib/' },
    { kind: 'building', title: 'entry' },
  ];
  const labels = captions.map((r, i) => {
    const box = videoLabelBox(ctx, r, exportSize('1080p'));
    assert.deepEqual(videoLabelBox(ctx, r, exportSize('4k')), box, 'the recorder applies the pixel ratio');
    return { ...box, x: 200 + i * 300, y: 200 };
  });
  // Include both the painted padding and the inter-label clearance.
  assert.equal(labels[0].w, 16 + 4 * 6 + 5 + 3 * 6 + 6);
  assert.equal(labels[1].w, 4 * 6 + 12 + 6);
  const tokens = recTokens(testState());
  drawCaptureLabels(ctx, labels, tokens);
  assert.deepEqual(text.map(t => t.value), ['demo', '42k', 'lib/', 'entry']);
  assert.deepEqual(text.map(t => t.ink), [tokens.townInk, tokens.subInk, tokens.dirInk, tokens.dirInk]);
  assert.deepEqual(text.map(t => t.font.split(' ')[1]), ['11.5px', '10px', '10.5px', '10px']);
  assert.match(text[0].font, /Spline Sans/, 'town labels use the UI sans typeface');
  assert.match(text[2].font, /monospace/, 'folder labels use monospace');
  assert.match(text[3].font, /monospace/, 'building code labels share the monospace typeface');
  assert.equal(scales.length, 0);
  const narrow = videoLabelBox(ctx, { kind: 'dir', title: 'long-name-'.repeat(10) }, { w: 320, h: 640 });
  assert.ok(narrow.w > 0 && narrow.w <= 320 - 26, 'leave room for the two viewport margins');
  drawCaptureLabels(ctx, [{ ...narrow, x: 160, y: 200 }], tokens);
  assert.deepEqual(scales, [narrow.rec.videoScale]);
});

test('video folders follow a moving obstacle one pixel at a time and never cover the HUD or icons', () => {
  const folder = { x: 200, y: 120, w: 100, h: 40 };
  const bounds = { right: 400, bottom: 300, hud: [{ x: 200, y: 160, w: 360, h: 30 }], icons: [{ x: 320, y: 120, w: 20, h: 60 }] };
  const obstacle = { x: 200, y: 130, w: 100, h: 40 };
  for (let y = 130; y < 160; y++) {
    assert.deepEqual(placeVideoFolder(folder, bounds, [{ ...obstacle, y }], 50), [200, y - 40]);
  }
  const wall = { x: 200, y: 120, w: 60, h: 280 };
  assert.deepEqual(placeVideoFolder(folder, { ...bounds, hud: [wall] }, [], 50), [120, 120]);
  assert.equal(placeVideoFolder(folder, { ...bounds, hud: [{ ...wall, w: 320 }] }, [], 50), null);
});

test('only movable folders may step sideways into an open space in a video', () => {
  const bounds = { right: 400, bottom: 300, hud: [{ x: 192, y: 125, w: 100, h: 280 }], icons: [] };
  const s = { id: 'one', x: 214, y: 120, prio: 25, fixed: false, html: '', cls: '', onclick() {},
    rec: { kind: 'dir', title: 'lib/', videoScale: 1 } };
  const folder = { s, x: s.x, y: s.y, w: 100, h: 40 };
  assert.equal(placeLabelBoxes([folder], bounds)[0]?.x, 292);
  const far = { ...folder, x: folder.x - 1 };
  assert.equal(placeLabelBoxes([far], bounds).length, 0, 'the caption must stay close to its folder');
  s.fixed = true;
  assert.deepEqual(placeLabelBoxes([folder], bounds), []);
});
