/** Pure camera zoom and multi-pointer (mouse drag, 1-finger pan, 2-finger pinch) gesture session. */
import { cancelCameraMotion, type Camera } from './camera.js';

// Leave room to pull back even when a large map already fits at 0.11.
export const MIN_CAMERA_SCALE = 0.05;
export const MAX_CAMERA_SCALE = 180;
export const MOUSE_DRAG_PX = 4;
export const TOUCH_DRAG_PX = 8;
export const PINCH_MIN_SPAN_PX = 8;

export interface PointerSample {
  id: number;
  x: number;
  y: number;
  type: string;
  time?: number;
}

export interface ZoomAnchor {
  ax: number;
  ay: number;
  tx: number;
  ty: number;
}

export interface ZoomResult {
  prevScale: number;
  nextScale: number;
}

export type GestureOutcome =
  | { kind: 'none' }
  | { kind: 'pan' }
  | { kind: 'pinch'; prevScale: number; nextScale: number }
  | { kind: 'tap'; x: number; y: number }
  | { kind: 'end'; moved: boolean };

interface ActivePointer { x: number; y: number; type: string }
interface PinchSpan { midX: number; midY: number; dist: number }

interface GestureState {
  pointers: Map<number, ActivePointer>;
  moved: boolean;
  fromLabel: boolean;
  dragStart: { x: number; y: number } | null;
  camStart: { x: number; y: number } | null;
  pinch: PinchSpan | null;
  samples: { x: number; y: number; time: number }[];
  revision: number;
}

export function clampCameraScale(scale: number) {
  return Math.max(MIN_CAMERA_SCALE, Math.min(MAX_CAMERA_SCALE, scale));
}

/** Scale the camera around (ax, ay) while placing that anchor at (tx, ty). */
export function zoomCameraAt(cam: Camera, anchor: ZoomAnchor, factor: number): ZoomResult {
  cancelCameraMotion(cam);
  const prevScale = cam.scale;
  const nextScale = clampCameraScale(prevScale * factor);
  const ratio = nextScale / prevScale;
  cam.userMoved = true;
  cam.x = anchor.tx - (anchor.ax - cam.x) * ratio;
  cam.y = anchor.ty - (anchor.ay - cam.y) * ratio;
  cam.scale = nextScale;
  cam.targetX = cam.x;
  cam.targetY = cam.y;
  cam.targetScale = nextScale;
  return { prevScale, nextScale };
}

/** Accumulate wheel impulses on the goal, but anchor each new goal to the visible map. */
export function easeWheelZoom(cam: Camera, anchor: ZoomAnchor, factor: number, reducedMotion = false): ZoomResult {
  const prevScale = cam.wheelEasing ? cam.targetScale : cam.scale;
  const nextScale = clampCameraScale(prevScale * factor);
  const ratio = nextScale / cam.scale;
  cancelCameraMotion(cam);
  cam.userMoved = true;
  cam.targetX = anchor.tx - (anchor.ax - cam.x) * ratio;
  cam.targetY = anchor.ty - (anchor.ay - cam.y) * ratio;
  cam.targetScale = nextScale;
  cam.wheelEasing = !reducedMotion;
  if (reducedMotion) {
    cam.x = cam.targetX;
    cam.y = cam.targetY;
    cam.scale = cam.targetScale;
  }
  return { prevScale, nextScale };
}

function samplePan(gs: GestureState, pt: PointerSample) {
  if (pt.time === undefined) return;
  gs.samples = gs.samples.filter(p => pt.time! - p.time <= 80);
  gs.samples.push({ x: pt.x, y: pt.y, time: pt.time });
}

function releasePan(gs: GestureState, pt: PointerSample, cam: Camera) {
  const first = gs.samples[0];
  const last = gs.samples.at(-1);
  if (!first || !last || pt.time === undefined || pt.time - last.time > 80) return;
  const elapsed = (pt.time - first.time) / 1000;
  if (elapsed <= 0 || cam.motionRevision !== gs.revision) return;
  const vx = (last.x - first.x) / elapsed;
  const vy = (last.y - first.y) / elapsed;
  const speed = Math.hypot(vx, vy);
  if (speed < 30) return;
  const gain = Math.min(0.45, 1400 / speed);
  cam.panVelocity = { x: vx * gain, y: vy * gain };
}

function measurePinch(pointers: Map<number, ActivePointer>): PinchSpan | null {
  const iter = pointers.values();
  const a = iter.next().value;
  const b = iter.next().value;
  if (!a || !b) return null;
  return { midX: (a.x + b.x) / 2, midY: (a.y + b.y) / 2, dist: Math.hypot(b.x - a.x, b.y - a.y) };
}

function anchorDrag(gs: GestureState, pt: ActivePointer, cam: Camera) {
  gs.dragStart = { x: pt.x, y: pt.y };
  gs.camStart = { x: cam.x, y: cam.y };
  gs.pinch = null;
  gs.samples = [];
}

function clearGesture(gs: GestureState) {
  gs.pointers.clear();
  gs.moved = false;
  gs.fromLabel = false;
  gs.dragStart = null;
  gs.camStart = null;
  gs.pinch = null;
  gs.samples = [];
}

function isSamePinch(a: PinchSpan, b: PinchSpan) {
  return a.midX === b.midX && a.midY === b.midY && a.dist === b.dist;
}

function applyPinchStep(gs: GestureState, cam: Camera): GestureOutcome {
  const next = measurePinch(gs.pointers);
  const prev = gs.pinch;
  gs.pinch = next;
  if (!prev || !next || prev.dist < PINCH_MIN_SPAN_PX || next.dist < PINCH_MIN_SPAN_PX || isSamePinch(prev, next)) {
    return { kind: 'none' };
  }
  const { prevScale, nextScale } = zoomCameraAt(
    cam,
    { ax: prev.midX, ay: prev.midY, tx: next.midX, ty: next.midY },
    next.dist / prev.dist,
  );
  return { kind: 'pinch', prevScale, nextScale };
}

function applyPanStep(gs: GestureState, pt: ActivePointer, cam: Camera): GestureOutcome {
  if (!gs.dragStart || !gs.camStart) return { kind: 'none' };
  const dx = pt.x - gs.dragStart.x;
  const dy = pt.y - gs.dragStart.y;
  const threshold = pt.type === 'touch' ? TOUCH_DRAG_PX : MOUSE_DRAG_PX;
  if (!gs.moved && Math.hypot(dx, dy) <= threshold) return { kind: 'none' };
  gs.moved = true;
  cam.userMoved = true;
  cam.x = gs.camStart.x + dx;
  cam.y = gs.camStart.y + dy;
  cam.targetX = cam.x;
  cam.targetY = cam.y;
  return { kind: 'pan' };
}

function handlePointerDown(gs: GestureState, pt: PointerSample, cam: Camera, onLabel: boolean) {
  cancelCameraMotion(cam);
  gs.revision = cam.motionRevision!;
  gs.samples = [];
  gs.pointers.set(pt.id, { x: pt.x, y: pt.y, type: pt.type });
  if (gs.pointers.size === 1) {
    gs.moved = false;
    gs.fromLabel = onLabel;
    anchorDrag(gs, pt, cam);
    samplePan(gs, pt);
    return;
  }
  gs.moved = true;
  gs.dragStart = null;
  gs.camStart = null;
  if (gs.pointers.size === 2) gs.pinch = measurePinch(gs.pointers);
}

function handlePointerMove(gs: GestureState, pt: PointerSample, cam: Camera): GestureOutcome {
  const cur = gs.pointers.get(pt.id);
  if (!cur) return { kind: 'none' };
  if (cam.motionRevision !== gs.revision) { clearGesture(gs); return { kind: 'none' }; }
  if (gs.pointers.size === 1) samplePan(gs, pt);
  cur.x = pt.x;
  cur.y = pt.y;
  const outcome = gs.pointers.size >= 2 ? applyPinchStep(gs, cam) : applyPanStep(gs, cur, cam);
  gs.revision = cam.motionRevision!;
  return outcome;
}

function handlePointerUp(gs: GestureState, pt: PointerSample, cam: Camera, options: { cancelled: boolean; reducedMotion: boolean }): GestureOutcome {
  const { cancelled, reducedMotion } = options;
  if (!gs.pointers.has(pt.id)) return { kind: 'none' };
  gs.pointers.delete(pt.id);
  if (gs.pointers.size === 0) {
    const wasTap = !cancelled && !gs.moved && !gs.fromLabel;
    const moved = gs.moved;
    if (moved && !cancelled && !reducedMotion) releasePan(gs, pt, cam);
    clearGesture(gs);
    return wasTap ? { kind: 'tap', x: pt.x, y: pt.y } : { kind: 'end', moved };
  }
  if (gs.pointers.size === 1) anchorDrag(gs, gs.pointers.values().next().value!, cam);
  else gs.pinch = measurePinch(gs.pointers);
  return { kind: 'end', moved: gs.moved };
}

export function createCanvasGestureSession() {
  const gs: GestureState = { pointers: new Map(), moved: false, fromLabel: false, dragStart: null, camStart: null, pinch: null, samples: [], revision: 0 };
  return {
    down: (pt: PointerSample, cam: Camera, onLabel = false) => handlePointerDown(gs, pt, cam, onLabel),
    move: (pt: PointerSample, cam: Camera) => handlePointerMove(gs, pt, cam),
    up: (pt: PointerSample, cam: Camera, cancelled = false, reducedMotion = false) => handlePointerUp(gs, pt, cam, { cancelled, reducedMotion }),
    reset: () => clearGesture(gs),
    isActive: () => gs.pointers.size > 0,
    isPinching: () => gs.pointers.size >= 2,
  };
}
