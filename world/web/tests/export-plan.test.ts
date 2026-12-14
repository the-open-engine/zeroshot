import assert from 'node:assert/strict';
import test from 'node:test';
import { EXPORT_FPS, EXPORT_LENGTHS, EXPORT_SIZES, exportFrac, exportFrameCount, exportPose, movingFrames, paceMap, EXPOSURE_S, exposureMs } from '../src/export-plan';

test('an exported clip sweeps the trimmed range once and rests on its last moment', () => {
  const frames = exportFrameCount(15);
  assert.equal(frames, 15 * EXPORT_FPS);
  assert.equal(exportFrac(0, frames, 0.2, 0.8), 0.2);
  const fracs = Array.from({ length: frames }, (_, i) => exportFrac(i, frames, 0.2, 0.8));
  assert.ok(fracs.every((f, i) => i === 0 || f >= fracs[i - 1]), 'time never runs backwards');
  const held = fracs.filter(f => f === 0.8).length;
  assert.ok(held >= EXPORT_FPS * 1.5 && held <= EXPORT_FPS * 2.5, `closing hold is long enough to read the totals, got ${held} frames`);
  assert.equal(fracs[movingFrames(frames)], 0.8, 'the hold starts on the frame the replay arrives');
  assert.ok(fracs[movingFrames(frames) - 1] < 0.8);
  assert.ok(movingFrames(8) > 8 / 2, 'a very short clip still spends most of its time moving');
});

test('the video viewport keeps the map centre and everything that was on screen', () => {
  const cam = { x: -300, y: 120, scale: 0.8, w: 1400, h: 900 };
  const size = { w: 1920, h: 1080 };
  const pose = exportPose(cam, size);
  const centre = (c: typeof cam | (typeof pose & typeof size)) => [(c.w / 2 - c.x) / c.scale, (c.h / 2 - c.y) / c.scale];
  assert.deepEqual(centre({ ...pose, ...size }).map(v => Math.round(v * 1e6)), centre(cam).map(v => Math.round(v * 1e6)));
  assert.ok(size.w / pose.scale >= cam.w / cam.scale - 1e-9 && size.h / pose.scale >= cam.h / cam.scale - 1e-9);
});

test('the longest clip at every size fits the desktop save limit', () => {
  for (const size of EXPORT_SIZES) {
    assert.ok(size.bitrate / 8 * Math.max(...EXPORT_LENGTHS) < 256 * 1024 * 1024, size.id);
    assert.equal((size.w * size.dpr) % 2 + (size.h * size.dpr) % 2, 0, 'encoders need even dimensions');
  }
});

const steps = (pace: (u: number) => number, n = 1000) => Array.from({ length: n + 1 }, (_, i) => pace(i / n));
/** Share of the clip spent inside the range slice [from, to). */
const clipShare = (pace: (u: number) => number, from: number, to: number) => {
  const at = steps(pace);
  return at.filter(frac => frac >= from && frac < to).length / at.length;
};

test('pacing spends the clip where the work happened, on any shape of history', () => {
  const shapes: Record<string, number[]> = {
    'a long dead gap then a busy stretch': Array.from({ length: 200 }, (_, i) => (i < 10 || i >= 150 ? 20 : 0)),
    'one short burst': Array.from({ length: 200 }, (_, i) => (i === 120 ? 500 : 0)),
    'steady work with one spike': Array.from({ length: 200 }, (_, i) => (i === 40 ? 300 : 3)),
  };
  for (const [name, curve] of Object.entries(shapes)) {
    const at = steps(paceMap(curve));
    assert.equal(at[0], 0, name);
    assert.ok(Math.abs(at.at(-1)! - 1) < 1e-9, name);
    assert.ok(at.every((frac, i) => i === 0 || frac >= at[i - 1]), `${name}: time never runs backwards`);
    assert.ok(Math.max(...at.slice(1).map((frac, i) => frac - at[i])) < 0.02, `${name}: no jump skips a visible part of the range`);
  }
  const gap = paceMap(shapes['a long dead gap then a busy stretch']);
  assert.ok(clipShare(gap, 0.1, 0.7) < 0.25, 'a dead 60% of the range takes under a quarter of the clip');
  assert.ok(clipShare(gap, 0.75, 1) > 0.5, 'the busy last quarter takes most of it');
  const burst = paceMap(shapes['one short burst']);
  assert.ok(clipShare(burst, 0.55, 0.65) > 0.6, 'a single burst gets most of the clip');
});

test('even or missing activity leaves the replay at a steady speed', () => {
  for (const curve of [new Array(64).fill(7), new Array(64).fill(0), []]) {
    const pace = paceMap(curve);
    for (const u of [0, 0.25, 0.5, 0.9, 1]) assert.ok(Math.abs(pace(u) - u) < 1e-9, `${curve.length}:${u}`);
  }
  const frames = exportFrameCount(15);
  assert.equal(exportFrac(Math.floor(frames / 3), frames, 0, 1, paceMap([0, 0, 9, 9])) > 0.5, true, 'the export follows the pace it is given');
});

test('the exposure is the replay time the clip covered in its last moments, so fast stretches reach further back', () => {
  const day = 86_400_000;
  const steady = (frame: number) => frame * day;
  const reach = Math.round(EXPOSURE_S * EXPORT_FPS);
  assert.equal(exposureMs(steady, 0), 0, 'the first frame has no past');
  assert.equal(exposureMs(steady, 5), 5 * day, 'early frames reach back to the start');
  assert.equal(exposureMs(steady, 1000), reach * day);
  assert.equal(exposureMs(frame => steady(frame) / 10, 1000), reach * day / 10, 'a slower stretch keeps less time in view');
  assert.equal(exposureMs(() => 7 * day, 1000), 0, 'a held moment shows only itself');
});
