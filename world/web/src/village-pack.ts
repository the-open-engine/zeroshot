/** Geometry helpers for recursive in-world zoom. */
import type { XY } from './village-types.js';
import type { ViewRect } from './view-cull.js';
import { P } from './iso-primitives.js';

/** Exact inverse isometric projection of the visible screen focal point (accounting for drawer inset). */
export function screenFocusWorld(cam: { x: number; y: number; scale: number; w: number; h: number }, rightInset = 0): XY {
  const sx = Math.max(120, cam.w - rightInset) * 0.5;
  const sy = cam.h * 0.5;
  const s = Math.max(0.05, cam.scale);
  const u = (sx - cam.x) / (32 * s);
  const v = (sy - cam.y) / (16 * s);
  return [(u + v) * 0.5, (v - u) * 0.5];
}

export function pointInVillageView(view: ViewRect, cx: number, cy: number, worldR: number) {
  const [sx, sy] = P(cx, cy);
  const rx = worldR * 52 + 24;
  const ry = worldR * 28 + 28;
  return sx + rx >= view.x0 && sx - rx <= view.x1 && sy + ry >= view.y0 && sy - ry <= view.y1;
}
