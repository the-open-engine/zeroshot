import assert from 'node:assert/strict';
import test from 'node:test';
import type { Camera } from '../src/camera';
import {
  createCanvasGestureSession,
  MAX_CAMERA_SCALE,
  MIN_CAMERA_SCALE,
  zoomCameraAt,
} from '../src/canvas-gestures';

function makeCam(overrides: Partial<Camera> = {}): Camera {
  return {
    x: 100,
    y: 50,
    scale: 1,
    w: 800,
    h: 600,
    dpr: 2,
    userMoved: false,
    targetX: 100,
    targetY: 50,
    targetScale: 1,
    ...overrides,
  };
}

test('single-pointer tap respects mouse and touch thresholds and never fires on cancel', () => {
  const cam = makeCam();
  const session = createCanvasGestureSession();

  // Mouse micro-jitter <= 4px stays a tap without nudging the camera.
  session.down({ id: 1, x: 200, y: 150, type: 'mouse' }, cam);
  assert.deepEqual(session.move({ id: 1, x: 203, y: 152, type: 'mouse' }, cam), { kind: 'none' });
  assert.equal(cam.x, 100);
  assert.equal(cam.userMoved, false);
  assert.deepEqual(session.up({ id: 1, x: 203, y: 152, type: 'mouse' }, cam), { kind: 'tap', x: 203, y: 152 });
  assert.equal(session.isActive(), false);

  // Touch jitter <= 8px stays a tap; exceeding 8px transitions to pan.
  session.down({ id: 2, x: 300, y: 200, type: 'touch' }, cam);
  assert.deepEqual(session.move({ id: 2, x: 305, y: 205, type: 'touch' }, cam), { kind: 'none' });
  assert.deepEqual(session.up({ id: 2, x: 305, y: 205, type: 'touch' }, cam), { kind: 'tap', x: 305, y: 205 });

  // Cancelled pointer clears cleanly without firing a tap.
  session.down({ id: 3, x: 300, y: 200, type: 'touch' }, cam);
  assert.deepEqual(session.up({ id: 3, x: 300, y: 200, type: 'touch' }, cam, true), { kind: 'end', moved: false });
  assert.equal(session.isActive(), false);
});

test('single-pointer drag pans camera relative to start and ends without a tap', () => {
  const cam = makeCam({ x: 40, y: 20 });
  const session = createCanvasGestureSession();

  session.down({ id: 1, x: 100, y: 100, type: 'touch' }, cam);
  assert.deepEqual(session.move({ id: 1, x: 135, y: 115, type: 'touch' }, cam), { kind: 'pan' });
  assert.equal(cam.x, 75);
  assert.equal(cam.y, 35);
  assert.equal(cam.targetX, 75);
  assert.equal(cam.targetY, 35);
  assert.equal(cam.userMoved, true);
  assert.deepEqual(session.up({ id: 1, x: 135, y: 115, type: 'touch' }, cam), { kind: 'end', moved: true });
});

test('gestures starting on a label pill leave taps to the pill while allowing pan and pinch', () => {
  const cam = makeCam({ x: 100, y: 50, scale: 1 });
  const session = createCanvasGestureSession();

  // Quick tap on a pill does not emit a canvas tap or mark moved.
  session.down({ id: 1, x: 195, y: 420, type: 'touch' }, cam, true);
  assert.deepEqual(session.up({ id: 1, x: 196, y: 421, type: 'touch' }, cam), { kind: 'end', moved: false });

  // Dragging starting on a pill pans the camera and reports moved: true so click is suppressed.
  session.down({ id: 2, x: 195, y: 420, type: 'touch' }, cam, true);
  assert.deepEqual(session.move({ id: 2, x: 245, y: 460, type: 'touch' }, cam), { kind: 'pan' });
  assert.equal(cam.x, 150);
  assert.equal(cam.y, 90);
  assert.deepEqual(session.up({ id: 2, x: 245, y: 460, type: 'touch' }, cam), { kind: 'end', moved: true });
});

test('two-finger pinch zooms around the moving midpoint and hands off smoothly to one-finger pan', () => {
  const cam = makeCam({ x: 100, y: 50, scale: 1 });
  const session = createCanvasGestureSession();

  // Start with two fingers centered at (200, 150), distance 100.
  const worldMidX = (200 - cam.x) / cam.scale;
  const worldMidY = (150 - cam.y) / cam.scale;
  session.down({ id: 1, x: 150, y: 150, type: 'touch' }, cam);
  session.down({ id: 2, x: 250, y: 150, type: 'touch' }, cam);
  assert.equal(session.isPinching(), true);

  // Spread fingers to distance 200 while shifting midpoint by (+20, -10) to (220, 140).
  session.move({ id: 1, x: 120, y: 140, type: 'touch' }, cam);
  const res = session.move({ id: 2, x: 320, y: 140, type: 'touch' }, cam);
  assert.equal(res.kind, 'pinch');
  assert.ok(Math.abs(cam.scale - 2) < 1e-6, `expected scale ~2, got ${cam.scale}`);
  // The original world midpoint now sits at the new screen midpoint (220, 140).
  assert.ok(Math.abs(cam.x + worldMidX * cam.scale - 220) < 1e-6);
  assert.ok(Math.abs(cam.y + worldMidY * cam.scale - 140) < 1e-6);

  // Lifting finger 2 re-anchors pan to finger 1 at (120, 140) with zero jump.
  const camBeforeLift = { x: cam.x, y: cam.y };
  assert.deepEqual(session.up({ id: 2, x: 320, y: 140, type: 'touch' }, cam), { kind: 'end', moved: true });
  assert.equal(session.isPinching(), false);
  assert.deepEqual(session.move({ id: 1, x: 145, y: 155, type: 'touch' }, cam), { kind: 'pan' });
  assert.ok(Math.abs(cam.x - (camBeforeLift.x + 25)) < 1e-6);
  assert.ok(Math.abs(cam.y - (camBeforeLift.y + 15)) < 1e-6);

  // Lifting the last finger never misfires a tap after a pinch.
  assert.deepEqual(session.up({ id: 1, x: 145, y: 155, type: 'touch' }, cam), { kind: 'end', moved: true });
  assert.equal(session.isActive(), false);
});

test('pinch ignores degenerate finger spans and zoomCameraAt clamps scale bounds', () => {
  const cam = makeCam({ scale: 1 });
  const session = createCanvasGestureSession();

  session.down({ id: 1, x: 100, y: 100, type: 'touch' }, cam);
  session.down({ id: 2, x: 102, y: 100, type: 'touch' }, cam);
  assert.deepEqual(session.move({ id: 2, x: 104, y: 100, type: 'touch' }, cam), { kind: 'none' });
  assert.equal(cam.scale, 1);

  session.reset();
  assert.equal(session.isActive(), false);

  zoomCameraAt(cam, { ax: 100, ay: 100, tx: 100, ty: 100 }, 1000);
  assert.equal(cam.scale, MAX_CAMERA_SCALE);
  zoomCameraAt(cam, { ax: 100, ay: 100, tx: 100, ty: 100 }, 1e-6);
  assert.equal(cam.scale, MIN_CAMERA_SCALE);
});
