import assert from 'node:assert/strict';
import test from 'node:test';
import { exportFracWithHold, exposureMs, movingFrames } from '../src/export-plan.js';
import { createGifEncoder, lzwEncode, quantizeRgba } from '../src/gif-encoder.js';
import {
  DEFAULT_RENDER_HUD,
  buildScriptedShots,
  defaultBitrate,
  interpolatePose,
  normalizeRenderJob,
  resolveRenderHud,
} from '../src/render-spec.js';
import type { TownId } from '../src/repository-bindings.js';

const town = (id: string) => id as TownId;

test('normalizeRenderJob enforces even dimensions, clamps ranges, and infers camera mode', () => {
  const job = normalizeRenderJob({
    width: 1081,
    height: 1919,
    dpr: 9,
    fps: 240,
    durationS: 10,
    pose: { x: 100, y: 200, scale: 1.5 },
  });
  assert.equal(job.width, 1080);
  assert.equal(job.height, 1918);
  assert.equal(job.dpr, 4);
  assert.equal(job.fps, 120);
  assert.equal(job.camera, 'static');
  assert.equal(job.followAction, false);
  assert.equal(job.bitrate, defaultBitrate(1080, 1918, 4, 120));
  assert.deepEqual(job.hud, DEFAULT_RENDER_HUD);

  const scripted = normalizeRenderJob({ shots: [{ at: 0, target: 'all' }] });
  assert.equal(scripted.camera, 'script');
  assert.equal(scripted.followAction, false);

  const customHud = resolveRenderHud({ date: false, watermark: '', title: 'Launch', accent: '#ff5500', logoUrl: '/api/render/logo' });
  assert.equal(customHud.date, false);
  assert.equal(customHud.watermark, '');
  assert.equal(customHud.title, 'Launch');
  assert.equal(customHud.accent, '#ff5500');
  assert.equal(customHud.logoUrl, '/api/render/logo');
  assert.equal(customHud.floaters, true);
});

test('interpolatePose interpolates linearly in world-center and log-scale space', () => {
  const viewport = { w: 1000, h: 500 };
  const a = { x: 500, y: 250, scale: 1 };
  const b = { x: 500 - 200 * 4, y: 250 - 100 * 4, scale: 4 };
  assert.deepEqual(interpolatePose(a, b, 0, viewport), a);
  const mid = interpolatePose(a, b, 0.5, viewport);
  assert.ok(Math.abs(mid.scale - 2) < 1e-9);
  const cx = (viewport.w / 2 - mid.x) / mid.scale;
  const cy = (viewport.h / 2 - mid.y) / mid.scale;
  assert.ok(Math.abs(cx - 100) < 1e-9);
  assert.ok(Math.abs(cy - 50) < 1e-9);
});

test('buildScriptedShots sorts seconds/at keyframes and honors cut, linear, and smooth easing', () => {
  const viewport = { w: 1280, h: 720 };
  const poses: Record<string, { pose: { x: number; y: number; scale: number }; subjects: TownId[]; place?: TownId }> = {
    all: { pose: { x: 640, y: 360, scale: 1 }, subjects: [town('a'), town('b')] },
    api: { pose: { x: 400, y: 200, scale: 2 }, subjects: [town('a')], place: town('a') },
  };
  const { plan, keyframes } = buildScriptedShots(
    [
      { seconds: 10, target: 'all', ease: 'linear' },
      { seconds: 0, target: 'all' },
      { seconds: 5, target: 'api', ease: 'cut', padding: 1.5, label: 'API' },
    ],
    shot => poses[shot.target || 'all'],
    10,
    viewport,
  );
  assert.deepEqual(keyframes.map(k => k.at), [0, 0.5, 1]);
  assert.equal(keyframes[1].pose.scale, 3);
  assert.equal(keyframes[1].label, 'API');
  // Cut stays on first pose just before t=0.5, then jumps at t=0.5.
  assert.equal(plan.camera(490).scale, 1);
  assert.equal(plan.camera(500).scale, 3);
  assert.deepEqual(plan.subject(500), [town('a')]);
  assert.deepEqual(plan.place?.(500), { townId: town('a'), shown: 1 });
  // Linear ease from scale 3 back to 1 at midpoint t=0.75 gives sqrt(3).
  assert.ok(Math.abs(plan.camera(750).scale - Math.sqrt(3)) < 1e-3);
});

test('custom fps, zero end-hold, and zero exposure honor export timing', () => {
  assert.equal(movingFrames(30, 30, 0), 29);
  assert.equal(exportFracWithHold(29, 29, 0.2, 0.8), 0.8);
  assert.equal(exposureMs(i => i * 1000, 10, 30, 0), 0);
  assert.equal(exposureMs(i => i * 1000, 15, 10, 1), 10_000);
});

test('GIF89a encoder quantizes RGBA, LZW-compresses, and emits valid looping GIF bytes', async () => {
  const rgba = new Uint8ClampedArray([
    255, 0, 0, 255, 0, 255, 0, 255,
    0, 0, 255, 255, 40, 40, 40, 255,
  ]);
  const indexed = quantizeRgba(rgba, 2, 2);
  assert.equal(indexed.length, 4);
  assert.ok(indexed[3] >= 216, 'neutral gray maps into dedicated grayscale ramp');
  assert.ok(lzwEncode(indexed).length > 0);

  const fakeCanvas = {
    width: 2,
    height: 2,
    getContext: () => ({ getImageData: () => ({ data: rgba }) }),
  } as unknown as HTMLCanvasElement;
  const enc = createGifEncoder(fakeCanvas, 15);
  assert.equal(enc.ext, 'gif');
  await enc.add(0);
  const blob = await enc.finish();
  const bytes = new Uint8Array(await blob.arrayBuffer());
  assert.equal(Buffer.from(bytes.subarray(0, 6)).toString('ascii'), 'GIF89a');
  assert.equal(bytes[bytes.length - 1], 0x3b);
});
