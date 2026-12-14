/** Pure camera projection, fitting, focusing, and damped animation (no DOM queries). */
import { P } from './iso-primitives.js';

export interface CameraPose { x: number; y: number; scale: number }
export interface Camera extends CameraPose {
  w: number; h: number; dpr: number; userMoved: boolean;
  /** Keep a chosen agent view through background snapshots without stopping its flight. */
  preserveOnRefresh?: boolean;
  targetX: number; targetY: number; targetScale: number;
  /** Frame-by-frame export supplies exact poses instead of interactive camera steps. */
  poseOwnedByExport?: boolean;
  wheelEasing?: boolean;
  panVelocity?: { x: number; y: number };
  /** Invalidates velocity samples held by an interrupted pointer gesture. */
  motionRevision?: number;
}
interface ViewportSize { w: number; h: number; rightInset?: number }
export interface Bounds { x1: number; y1: number; x2: number; y2: number; topZ?: number }

/** Closest the map frames the whole world, and one repository. */
export const FIT_ALL_MAX_SCALE = 1.2;
export const FOCUS_MAX_SCALE = 1.48;

export function boundsToCamera(b: Bounds, viewport: ViewportSize, maxScale = 1.35) {
  const topZ = b.topZ || 90;
  const corners = [P(b.x1, b.y1, topZ), P(b.x2, b.y1, topZ), P(b.x2, b.y2, -20), P(b.x1, b.y2, -20)];
  const xs = corners.map(p => p[0]);
  const ys = corners.map(p => p[1]);
  const left = Math.min(...xs) - 70;
  const right = Math.max(...xs) + 70;
  const top = Math.min(...ys) - 55;
  const bottom = Math.max(...ys) + 78;
  const availW = Math.max(240, viewport.w - (viewport.rightInset || 0));
  const availH = Math.max(1, viewport.h);
  const scale = Math.max(0.11, Math.min(availW / (right - left), availH / (bottom - top), maxScale));
  return { scale, x: (availW - (right + left) * scale) / 2, y: (availH - (bottom + top) * scale) / 2 };
}

export function stationCamera(station: { x: number; y: number }, viewport: ViewportSize) {
  const [x, y] = P(station.x, station.y, 17);
  const scale = Math.min(2.2, viewport.w / 155, viewport.h / 128);
  return { scale, x: viewport.w / 2 - x * scale, y: viewport.h / 2 - y * scale };
}

export function areaToCamera(
  wx: number,
  wy: number,
  worldRadius: number,
  viewport: ViewportSize,
  opts: number | { maxScale?: number; minScale?: number } = 160,
) {
  const maxScale = typeof opts === 'number' ? opts : (opts.maxScale ?? 160);
  const minScale = typeof opts === 'number' ? 0.4 : Math.min(maxScale, opts.minScale ?? 0.4);
  const [px, py] = P(wx, wy, 0);
  const availW = Math.max(240, viewport.w - (viewport.rightInset || 0));
  const availH = Math.max(1, viewport.h);
  const spanX = Math.max(3, worldRadius * 190);
  const spanY = Math.max(2, worldRadius * 108);
  const scale = Math.max(minScale, Math.min(availW / spanX, availH / spanY, maxScale));
  return { scale, x: availW * 0.5 - px * scale, y: availH * 0.5 - py * scale };
}

export function applyCameraGoal(cam: Camera, goal: CameraPose, instant: boolean) {
  cancelCameraMotion(cam);
  cam.targetScale = goal.scale;
  cam.targetX = goal.x;
  cam.targetY = goal.y;
  if (instant) {
    cam.scale = goal.scale;
    cam.x = goal.x;
    cam.y = goal.y;
  }
}

/** Interrupt user motion at the visible pose; unrelated HUD input may preserve a focus flight. */
export function cancelCameraMotion(cam: Camera, preserveFocus = false) {
  const keepGoal = preserveFocus && !cam.wheelEasing && !cam.panVelocity;
  cam.panVelocity = undefined;
  cam.wheelEasing = false;
  cam.motionRevision = (cam.motionRevision ?? 0) + 1;
  if (keepGoal) return;
  cam.targetX = cam.x;
  cam.targetY = cam.y;
  cam.targetScale = cam.scale;
}

/** Velocity is in screen pixels/second. Integrate the decay exactly at any refresh rate. */
function stepPanGlide(cam: Camera, dt: number) {
  const velocity = cam.panVelocity!;
  const speed = Math.hypot(velocity.x, velocity.y);
  const stopAt = Math.max(0, Math.log(speed / 3) / 10);
  const elapsed = Math.min(dt, stopAt);
  const decay = Math.exp(-10 * elapsed);
  cam.x += velocity.x * (1 - decay) / 10;
  cam.y += velocity.y * (1 - decay) / 10;
  cam.targetX = cam.x;
  cam.targetY = cam.y;
  velocity.x *= decay;
  velocity.y *= decay;
  if (dt >= stopAt) cam.panVelocity = undefined;
  return Boolean(cam.panVelocity);
}

/** dt is elapsed seconds, never a frame count. userMoved only controls refresh ownership. */
export function stepCamera(cam: Camera, dt = 1 / 60, reducedMotion = false) {
  if (cam.poseOwnedByExport) return false;
  if (reducedMotion) {
    cam.panVelocity = undefined;
    cam.x = cam.targetX;
    cam.y = cam.targetY;
    cam.scale = cam.targetScale;
    cam.wheelEasing = false;
    return false;
  }
  if (!Number.isFinite(dt) || dt <= 0) return false;
  if (cam.panVelocity) return stepPanGlide(cam, dt);
  const dx = cam.targetX - cam.x;
  const dy = cam.targetY - cam.y;
  const ds = cam.targetScale - cam.scale;
  if (Math.abs(dx) > 0.05 || Math.abs(dy) > 0.05 || Math.abs(ds) > cam.scale * 0.0001) {
    const damping = -Math.expm1(-15 * dt);
    cam.x += dx * damping;
    cam.y += dy * damping;
    cam.scale += ds * damping;
    return true;
  }
  cam.x = cam.targetX;
  cam.y = cam.targetY;
  cam.scale = cam.targetScale;
  cam.wheelEasing = false;
  return false;
}
