import assert from 'node:assert/strict';
import test from 'node:test';
import { cameraman } from '../src/cameraman';
import { testState } from './state-fixture';
import { applyCameraGoal, boundsToCamera, cancelCameraMotion, stepCamera, type Camera } from '../src/camera';
import { createCanvasGestureSession, easeWheelZoom, zoomCameraAt, MIN_CAMERA_SCALE, MAX_CAMERA_SCALE } from '../src/canvas-gestures';

const camera = (): Camera => ({ x: 100, y: 50, scale: 1, targetX: 100, targetY: 50, targetScale: 1, w: 800, h: 600, dpr: 1, userMoved: false });
const anchor = { ax: 270, ay: 170, tx: 270, ty: 170 };
const near = (a: number, b: number) => assert.ok(Math.abs(a - b) < 1e-8, `${a} != ${b}`);
function advance(cam: Camera, hz: number, seconds: number) {
  for (let n = 0; n < Math.round(hz * seconds); n++) stepCamera(cam, 1 / hz);
}
function fling(cam: Camera, options = { cancelled: false, reduce: false, release: 55 }) {
  const gesture = createCanvasGestureSession();
  const sample = (x: number, time: number) => ({ id: 1, x, y: 100, time, type: 'mouse' });
  gesture.down(sample(100, 0), cam);
  gesture.move(sample(125, 25), cam);
  gesture.move(sample(150, 50), cam);
  gesture.up(sample(150, options.release), cam, options.cancelled, options.reduce);
  return gesture;
}

test('wheel eases around the visible cursor at 60, 120 and 144 Hz, accumulating impulses and clamping', () => {
  const results = [60, 120, 144].map(hz => {
    const cam = camera();
    easeWheelZoom(cam, anchor, 1.2);
    easeWheelZoom(cam, anchor, 1.2);
    assert.equal(cam.scale, 1);
    near(cam.targetScale, 1.44);
    for (let n = 0; n < hz / 2; n++) {
      stepCamera(cam, 1 / hz);
      near(cam.x + 170 * cam.scale, anchor.tx);
      near(cam.y + 120 * cam.scale, anchor.ty);
    }
    return cam;
  });
  near(results[0].scale, results[1].scale);
  near(results[0].scale, results[2].scale);
  const cam = results[0];
  for (const [factor, scale] of [[1e9, MAX_CAMERA_SCALE], [1e-9, MIN_CAMERA_SCALE]]) {
    easeWheelZoom(cam, anchor, factor);
    advance(cam, 60, 2);
    assert.equal(cam.scale, scale);
  }
});

test('wheel and pinch can pull back past the widest fit and zoom back in around the same point', () => {
  const cam = camera();
  const fit = boundsToCamera({ x1: -100, y1: -100, x2: 100, y2: 100 }, cam);
  applyCameraGoal(cam, fit, true);
  const wx = (anchor.ax - cam.x) / cam.scale;
  const wy = (anchor.ay - cam.y) / cam.scale;
  easeWheelZoom(cam, anchor, 0.75);
  advance(cam, 60, 2);
  near(cam.scale, fit.scale * 0.75);

  const fingers = createCanvasGestureSession();
  const touch = (id: number, dx: number) => ({ id, x: anchor.ax + dx, y: anchor.ay, type: 'touch' });
  fingers.down(touch(1, -100), cam);
  fingers.down(touch(2, 100), cam);
  fingers.move(touch(1, -50), cam);
  fingers.move(touch(2, 50), cam);
  near(cam.scale, 0.05);
  near(cam.x + wx * cam.scale, anchor.ax);
  near(cam.y + wy * cam.scale, anchor.ay);
  fingers.move(touch(2, 60), cam);
  near(cam.scale, 0.055);
  near(cam.x + wx * cam.scale, anchor.ax + 5);
});

test('changing wheel anchors uses the world point under the current cursor; label pull reaches its destination', () => {
  const cam = camera();
  easeWheelZoom(cam, anchor, 1.2);
  stepCamera(cam, 1 / 60);
  const next = { ax: 350, ay: 250, tx: 365, ty: 255 };
  const world = [(next.ax - cam.x) / cam.scale, (next.ay - cam.y) / cam.scale];
  easeWheelZoom(cam, next, 1.2);
  advance(cam, 120, 2);
  near(cam.x + world[0] * cam.scale, next.tx);
  near(cam.y + world[1] * cam.scale, next.ty);
});

test('focus flights use elapsed seconds even after manual movement', () => {
  const results = [60, 120, 144].map(hz => {
    const cam = camera();
    cam.userMoved = true;
    applyCameraGoal(cam, { x: -100, y: 300, scale: 3 }, false);
    advance(cam, hz, 0.5);
    return cam;
  });
  for (const cam of results.slice(1)) {
    near(cam.x, results[0].x);
    near(cam.y, results[0].y);
    near(cam.scale, results[0].scale);
  }
});

test('release glides a bounded distance and stops at the same position at any frame rate', () => {
  const results = [60, 120, 144].map(hz => {
    const cam = camera();
    fling(cam);
    assert.equal(cam.x, 150);
    stepCamera(cam, 1 / hz);
    assert.ok(cam.x > 150);
    advance(cam, hz, 2);
    assert.ok(cam.x > 160 && cam.x < 200);
    assert.equal(cam.panVelocity, undefined);
    assert.equal(stepCamera(cam, 1), false);
    return cam.x;
  });
  near(results[0], results[1]);
  near(results[0], results[2]);
});

test('stationary releases, pointer cancellation and reduced motion never launch a glide', () => {
  for (const options of [{ cancelled: true, reduce: false, release: 55 }, { cancelled: false, reduce: true, release: 55 }, { cancelled: false, reduce: false, release: 200 }]) {
    const cam = camera();
    fling(cam, options);
    advance(cam, 60, 1);
    assert.equal(cam.x, 150);
  }
});

test('pointerdown, wheel, pinch, explicit cancellation and programmatic focus interrupt inertia', () => {
  const interrupt = [
    (cam: Camera) => createCanvasGestureSession().down({ id: 2, x: 10, y: 20, type: 'touch', time: 60 }, cam),
    (cam: Camera) => easeWheelZoom(cam, anchor, 1.1),
    (cam: Camera) => zoomCameraAt(cam, anchor, 1.1),
    (cam: Camera) => cancelCameraMotion(cam),
    (cam: Camera) => applyCameraGoal(cam, { x: 20, y: 40, scale: 2 }, false),
  ];
  for (const stop of interrupt) {
    const cam = camera();
    fling(cam);
    assert.ok(cam.panVelocity);
    stop(cam);
    assert.equal(cam.panVelocity, undefined);
  }
  const cam = camera();
  const gesture = createCanvasGestureSession();
  gesture.down({ id: 1, x: 0, y: 0, type: 'mouse', time: 0 }, cam);
  gesture.move({ id: 1, x: 40, y: 0, type: 'mouse', time: 30 }, cam);
  applyCameraGoal(cam, { x: 0, y: 0, scale: 2 }, false);
  gesture.up({ id: 1, x: 40, y: 0, type: 'mouse', time: 35 }, cam);
  assert.equal(cam.panVelocity, undefined, 'interrupted gesture must not relaunch on pointerup');
});

test('reduced motion snaps wheel/focus goals and clears an existing glide', () => {
  const cam = camera();
  easeWheelZoom(cam, anchor, 1.2, true);
  assert.equal(cam.scale, 1.2);
  near(cam.x + 170 * cam.scale, anchor.tx);
  applyCameraGoal(cam, { x: 10, y: 20, scale: 3 }, false);
  stepCamera(cam, 1 / 60, true);
  assert.equal(cam.x, 10);
  assert.equal(cam.scale, 3);
  fling(cam);
  const x = cam.x;
  stepCamera(cam, 1 / 60, true);
  assert.equal(cam.x, x);
  assert.equal(cam.panVelocity, undefined);
});

test('pinch release does not inherit the preceding pan velocity', () => {
  const cam = camera();
  const gesture = createCanvasGestureSession();
  const a = (x: number, time: number) => ({ id: 1, x, y: 100, time, type: 'touch' });
  const b = (x: number, time: number) => ({ id: 2, x, y: 100, time, type: 'touch' });
  gesture.down(a(100, 0), cam);
  gesture.move(a(140, 20), cam);
  gesture.down(b(200, 25), cam);
  gesture.move(b(220, 40), cam);
  gesture.up(b(220, 45), cam);
  gesture.up(a(140, 50), cam);
  assert.equal(cam.panVelocity, undefined);
});


test('export camera poses are deterministic after an interrupted interactive glide', () => {
  const state = testState();
  state.cam = camera();
  const goal = { x: -150, y: 70, scale: 2 };
  const film = cameraman(state, { camera: () => goal, subject: () => ['0'] });
  fling(state.cam);
  film(1);
  assert.equal(state.cam.panVelocity, undefined);
  near(state.cam.x, goal.x);
  near(state.cam.y, goal.y);
  near(state.cam.scale, goal.scale);
  easeWheelZoom(state.cam, anchor, 1.2);
  film(1);
  near(state.cam.x, goal.x);
  near(state.cam.y, goal.y);
  near(state.cam.scale, goal.scale);
  assert.equal(stepCamera(state.cam, 1 / 60), false);
});

test('unrelated HUD input and blur stop user motion while preserving a focus flight', () => {
  const cam = camera();
  applyCameraGoal(cam, { x: 200, y: 300, scale: 2 }, false);
  stepCamera(cam, 1 / 60);
  cancelCameraMotion(cam, true);
  advance(cam, 60, 1);
  assert.equal(cam.x, 200);
  assert.equal(cam.y, 300);
  assert.equal(cam.scale, 2);
  fling(cam);
  cancelCameraMotion(cam, true);
  assert.equal(cam.panVelocity, undefined);
  easeWheelZoom(cam, anchor, 1.2);
  cancelCameraMotion(cam, true);
  const x = cam.x;
  advance(cam, 60, 1);
  assert.equal(cam.x, x);
});
