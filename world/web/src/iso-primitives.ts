/** Core DIP-clean isometric Canvas2D primitives taking explicit `ctx` and `lodScale`. */
import { primitiveShadow } from './lighting/index';
import { shade } from './math.js';

interface Solid {
  x: number; y: number; z?: number;
  rx: number; ry: number; tall: number; colour: string; bandHex?: string; shadow?: number | false;
}

/** Camera scale from which facades show arched panes, awnings, colonnades, timber and skylights: a single town fitted to the screen. */
export const FACADE_LOD = 0.45;

export function P(x: number, y: number, z = 0): [number, number] {
  return [(x - y) * 32, (x + y) * 16 - z];
}

export function toScreen(cam: { scale: number; x: number; y: number }, x: number, y: number, z = 0) {
  const [px, py] = P(x, y, z);
  return [px * cam.scale + cam.x, py * cam.scale + cam.y];
}

export function poly(ctx: CanvasRenderingContext2D, points: number[][], fill: string | CanvasGradient | null, stroke: string | null = null, lw = 1) {
  ctx.beginPath();
  points.forEach((p, i) => (i ? ctx.lineTo(p[0], p[1]) : ctx.moveTo(p[0], p[1])));
  ctx.closePath();
  if (fill) { ctx.fillStyle = fill; ctx.fill(); }
  if (stroke) { ctx.strokeStyle = stroke; ctx.lineWidth = lw; ctx.stroke(); }
}

export function box(ctx: CanvasRenderingContext2D, spec: Solid) {
  const { x, y, z = 0, rx, ry, tall, colour } = spec;
  primitiveShadow(ctx, spec, tall);
  const a = P(x - rx, y - ry, z);
  const b = P(x + rx, y - ry, z);
  const c = P(x + rx, y + ry, z);
  const d = P(x - rx, y + ry, z);
  const up = (p: number[]) => [p[0], p[1] - tall];
  poly(ctx, [d, c, up(c), up(d)], shade(colour, -34));
  poly(ctx, [c, b, up(b), up(c)], shade(colour, -12));
  poly(ctx, [up(a), up(b), up(c), up(d)], colour);
}

export function faceAt(a: number[], b: number[], u: number, z: number) {
  return P(a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u, z);
}

export function octPts(x: number, y: number, rx: number, ry: number, z: number) {
  const pts = [];
  for (let k = 0; k < 8; k++) {
    const a = k * Math.PI / 4;
    pts.push(P(x + Math.cos(a) * rx, y + Math.sin(a) * ry, z));
  }
  return pts;
}

export function cylinder(ctx: CanvasRenderingContext2D, spec: Solid, lodScale = 1) {
  const { x, y, z = 0, rx, ry, tall, colour, bandHex = null } = spec;
  primitiveShadow(ctx, spec, tall);
  const bot = octPts(x, y, rx, ry, z);
  const top = octPts(x, y, rx, ry, z + tall);
  const faces = [[2, -38], [1, -26], [0, -12], [7, -2]];
  for (const [k, sh] of faces) {
    const n = (k + 1) % 8;
    poly(ctx, [bot[k], bot[n], top[n], top[k]], shade(colour, sh));
  }
  poly(ctx, top, colour);
  if (bandHex && tall >= 12 && lodScale >= FACADE_LOD) {
    const mid = octPts(x, y, rx, ry, z + tall * 0.55);
    ctx.save();
    ctx.strokeStyle = bandHex;
    ctx.lineWidth = 1.1;
    ctx.beginPath();
    ctx.moveTo(mid[7][0], mid[7][1]);
    for (const idx of [0, 1, 2, 3]) ctx.lineTo(mid[idx][0], mid[idx][1]);
    ctx.stroke();
    ctx.restore();
  }
}

export function drawCanvasRoundedRect(c: CanvasRenderingContext2D, rect: { x: number; y: number; w: number; h: number; r: number }) {
  const { x, y, w, h, r } = rect;
  const rr = Math.min(r, w / 2, h / 2);
  c.beginPath();
  c.moveTo(x + rr, y);
  c.arcTo(x + w, y, x + w, y + h, rr);
  c.arcTo(x + w, y + h, x, y + h, rr);
  c.arcTo(x, y + h, x, y, rr);
  c.arcTo(x, y, x + w, y, rr);
  c.closePath();
}
