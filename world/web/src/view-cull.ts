/** Viewport culling in world pixels, so frames skip what the camera cannot see. */
import type { Bounds } from './camera.js';
import { P } from './iso-primitives.js';

export interface ViewRect { x0: number; y0: number; x1: number; y1: number }
interface CullCamera { x: number; y: number; scale: number; w: number; h: number }

/** Pixel padding around a ground point: `side` either way, `up` for height above it, `down` for shadows below. */
export interface SpritePad { side: number; up: number; down: number }

export const TREE_PAD: SpritePad = { side: 48, up: 72, down: 32 };
/** Walls, rubble, flora and crows can reach past a compound's layout bounds. */
export const COMPOUND_PAD = 160;
export const NODE_PAD = 96;

export function cameraViewRect(cam: CullCamera): ViewRect {
  return { x0: -cam.x / cam.scale, y0: -cam.y / cam.scale, x1: (cam.w - cam.x) / cam.scale, y1: (cam.h - cam.y) / cam.scale };
}

export function pointInView(view: ViewRect, x: number, y: number, pad: SpritePad) {
  const [sx, sy] = P(x, y);
  return sx + pad.side >= view.x0 && sx - pad.side <= view.x1 && sy + pad.down >= view.y0 && sy - pad.up <= view.y1;
}

export function boundsInView(view: ViewRect, b: Bounds, pad: number) {
  const left = (b.x1 - b.y2) * 32, right = (b.x2 - b.y1) * 32;
  const top = (b.x1 + b.y1) * 16 - (b.topZ || 90), bottom = (b.x2 + b.y2) * 16;
  return right + pad >= view.x0 && left - pad <= view.x1 && bottom + pad >= view.y0 && top - pad <= view.y1;
}
