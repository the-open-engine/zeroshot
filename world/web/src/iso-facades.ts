/** Architectural isometric facade, roof-crown, and rotated wall-plane Canvas2D helpers. */
import { radialGlow } from './lighting/index';
import type { Position } from './layout/types.js';
import type { RoofSpec } from './skin-types.js';
import { FACADE_LOD, faceAt, octPts, P, poly } from './iso-primitives.js';
import { shade } from './math.js';

const OCT_ORDER_CONICAL = [[3, -46], [4, -52], [5, -50], [6, -38], [2, -34], [1, -22], [0, -10], [7, 2]];
const OCT_ORDER_DOME = [[3, -44], [4, -50], [5, -46], [6, -34], [2, -32], [1, -20], [0, -6], [7, 6]];

export function withIsoWallPlane(ctx: CanvasRenderingContext2D, spec: Position & { z: number; angle?: number }, drawFn: (ctx: CanvasRenderingContext2D) => void) {
  const [sx, sy] = P(spec.x, spec.y, spec.z);
  ctx.save();
  ctx.translate(sx, sy);
  ctx.transform(0.90, 0.44, 0, 1, 0, 0);
  if (spec.angle != null) ctx.rotate(spec.angle);
  drawFn(ctx);
  ctx.restore();
}

export function drawConicalRoof(ctx: CanvasRenderingContext2D, spec: RoofSpec) {
  const { x, y, rx, ry, baseZ, height, roofHex } = spec;
  const ring = octPts(x, y, rx, ry, baseZ);
  const apex = P(x, y, baseZ + height);
  for (const [k, sh] of OCT_ORDER_CONICAL) {
    poly(ctx, [ring[k], ring[(k + 1) % 8], apex], shade(roofHex, sh));
  }
  return apex;
}

export function drawDome(ctx: CanvasRenderingContext2D, spec: RoofSpec) {
  const { x, y, rx, ry, baseZ, height, roofHex, finial = true } = spec;
  const rings = [
    octPts(x, y, rx, ry, baseZ),
    octPts(x, y, rx * 0.86, ry * 0.86, baseZ + height * 0.46),
    octPts(x, y, rx * 0.48, ry * 0.48, baseZ + height * 0.84),
  ];
  const apex = P(x, y, baseZ + height);
  for (let tier = 0; tier < 2; tier++) {
    const lift = tier * 9;
    const r0 = rings[tier];
    const r1 = rings[tier + 1];
    for (const [k, sh] of OCT_ORDER_DOME) {
      const n = (k + 1) % 8;
      poly(ctx, [r0[k], r0[n], r1[n], r1[k]], shade(roofHex, sh + lift));
    }
  }
  const topR = rings[2];
  for (const [k, sh] of OCT_ORDER_DOME) {
    poly(ctx, [topR[k], topR[(k + 1) % 8], apex], shade(roofHex, sh + 16));
  }
  if (!finial) return apex;
  const tip = P(x, y, baseZ + height + 5.5);
  ctx.save();
  ctx.strokeStyle = '#caa34a';
  ctx.lineWidth = 1.4;
  ctx.beginPath();
  ctx.moveTo(apex[0], apex[1]);
  ctx.lineTo(tip[0], tip[1]);
  ctx.stroke();
  ctx.fillStyle = '#efd27a';
  ctx.beginPath();
  ctx.arc(tip[0], tip[1], 1.6, 0, 7);
  ctx.fill();
  ctx.restore();
  return tip;
}

export function drawWallWindows(ctx: CanvasRenderingContext2D, spec: { a: number[]; b: number[]; z0: number; z1: number; count: number; fill: string | null; lit?: boolean; arched?: boolean; frame?: string | null }, lodScale = 1) {
  const { a, b, z0, z1, count, fill, arched = false, frame = null } = spec;
  if (count <= 0 || z1 <= z0 + 1) return;
  const step = 0.72 / count;
  const w = Math.min(0.16, step * 0.54);
  for (let i = 0; i < count; i++) {
    const u0 = 0.14 + i * step + (step - w) * 0.5;
    const u1 = u0 + w;
    if (spec.lit && fill && lodScale >= 0.5) {
      const [x, y] = faceAt(a, b, (u0 + u1) / 2, (z0 + z1) / 2);
      radialGlow(ctx, {x, y, rx: 7, ry: Math.max(5, z1 - z0), color: fill, alpha: 0.32});
    }
    if (arched && lodScale >= FACADE_LOD) {
      const midZ = z0 + (z1 - z0) * 0.72;
      poly(ctx, [faceAt(a, b, u0, z0), faceAt(a, b, u1, z0), faceAt(a, b, u1, midZ),
        faceAt(a, b, (u0 + u1) * 0.5, z1), faceAt(a, b, u0, midZ)], fill, frame, 0.8);
    } else {
      poly(ctx, [faceAt(a, b, u0, z0), faceAt(a, b, u1, z0), faceAt(a, b, u1, z1), faceAt(a, b, u0, z1)], fill, frame, 0.8);
    }
  }
}

/** A doorway centred at `u` along a wall; arched once facades show detail. */
export function drawDoorway(ctx: CanvasRenderingContext2D, spec: { a: number[]; b: number[]; z0: number; height: number; fill: string; u?: number; width?: number }, lodScale = 1) {
  const { a, b, z0, height, fill, u = 0.5, width = 0.16 } = spec;
  if (height < 3) return;
  const u0 = u - width / 2, u1 = u + width / 2, top = z0 + height;
  if (lodScale >= FACADE_LOD) {
    const spring = top - Math.min(3, height * 0.3);
    poly(ctx, [faceAt(a, b, u0, z0), faceAt(a, b, u1, z0), faceAt(a, b, u1, spring), faceAt(a, b, u, top), faceAt(a, b, u0, spring)], fill);
  } else {
    poly(ctx, [faceAt(a, b, u0, z0), faceAt(a, b, u1, z0), faceAt(a, b, u1, top), faceAt(a, b, u0, top)], fill);
  }
}

export function drawAwning(ctx: CanvasRenderingContext2D, spec: { a: number[]; b: number[]; z: number; ox: number; oy: number; col: string; stripeCol?: string }, lodScale = 1) {
  const { a, b, z, ox, oy, col, stripeCol } = spec;
  const drop = 3.4;
  const u0 = 0.12;
  const u1 = 0.88;
  const p = (u: number, out: number, dz: number) => P(a[0] + (b[0] - a[0]) * u + ox * out, a[1] + (b[1] - a[1]) * u + oy * out, z - dz);
  poly(ctx, [p(u0, 0, 0), p(u1, 0, 0), p(u1, 1, drop), p(u0, 1, drop)], col, shade(col, -28), 0.7);
  if (lodScale >= 0.78 && stripeCol) {
    for (let i = 0; i < 4; i += 2) {
      const s0 = u0 + (u1 - u0) * (i / 4);
      const s1 = u0 + (u1 - u0) * ((i + 1) / 4);
      poly(ctx, [p(s0, 0, 0), p(s1, 0, 0), p(s1, 1, drop), p(s0, 1, drop)], stripeCol);
    }
  }
}

export function drawTimberFrame(ctx: CanvasRenderingContext2D, spec: { a: number[]; b: number[]; z0: number; z1: number; posts?: number; cross?: boolean }, lodScale = 1) {
  const { a, b, z0, z1, posts = 3, cross = false } = spec;
  ctx.save();
  ctx.strokeStyle = 'rgba(92,62,34,.52)';
  ctx.lineWidth = 1.4;
  for (let i = 0; i < posts; i++) {
    const u = posts === 1 ? 0.5 : 0.05 + (i / (posts - 1)) * 0.9;
    const p0 = faceAt(a, b, u, z0);
    const p1 = faceAt(a, b, u, z1);
    ctx.beginPath();
    ctx.moveTo(p0[0], p0[1]);
    ctx.lineTo(p1[0], p1[1]);
    ctx.stroke();
  }
  const h0 = faceAt(a, b, 0.04, z0 + (z1 - z0) * 0.52);
  const h1 = faceAt(a, b, 0.96, z0 + (z1 - z0) * 0.52);
  ctx.beginPath();
  ctx.moveTo(h0[0], h0[1]);
  ctx.lineTo(h1[0], h1[1]);
  ctx.stroke();
  if (cross && lodScale >= 0.85) {
    const c1 = faceAt(a, b, 0.08, z0 + 2);
    const c2 = faceAt(a, b, 0.46, z0 + (z1 - z0) * 0.5);
    const c3 = faceAt(a, b, 0.92, z0 + 2);
    const c4 = faceAt(a, b, 0.54, z0 + (z1 - z0) * 0.5);
    ctx.lineWidth = 1.05;
    ctx.beginPath();
    ctx.moveTo(c1[0], c1[1]);
    ctx.lineTo(c2[0], c2[1]);
    ctx.moveTo(c3[0], c3[1]);
    ctx.lineTo(c4[0], c4[1]);
    ctx.stroke();
  }
  ctx.restore();
}

export function drawColonnade(ctx: CanvasRenderingContext2D, spec: { a: number[]; b: number[]; z0: number; z1: number; count: number; fill?: string }) {
  const { a, b, z0, z1, count, fill = '#4b463d' } = spec;
  if (count <= 0 || z1 <= z0 + 2) return;
  const step = 0.78 / count;
  const w = step * 0.62;
  for (let i = 0; i < count; i++) {
    const u0 = 0.11 + i * step + (step - w) * 0.5;
    const u1 = u0 + w;

    const archZ = z0 + (z1 - z0) * 0.68;
    poly(ctx, [faceAt(a, b, u0, z0), faceAt(a, b, u1, z0), faceAt(a, b, u1, archZ),
      faceAt(a, b, (u0 + u1) * 0.5, z1), faceAt(a, b, u0, archZ)], fill);
  }
}
