/** OCP roof style renderers, breached roofs, and blueprint cages. */
import { radialGlow } from './lighting/index';
import type { Position } from './layout/types.js';
import type { RoofSpec } from './skin-types.js';
import { drawConicalRoof, drawDome } from './iso-facades.js';
import { box, FACADE_LOD, P, poly } from './iso-primitives.js';
import { prng, shade, strSeed } from './math.js';

function roofCorners(x: number, y: number, rx: number, ry: number, baseZ: number) {
  return {
    n: P(x - rx, y - ry, baseZ),
    e: P(x + rx, y - ry, baseZ),
    s: P(x + rx, y + ry, baseZ),
    w: P(x - rx, y + ry, baseZ),
  };
}

function strokePolyline(ctx: CanvasRenderingContext2D, pts: number[][], colour: string, width: number) {
  ctx.save();
  ctx.strokeStyle = colour;
  ctx.lineWidth = width;
  ctx.beginPath();
  pts.forEach((p, i) => (i ? ctx.lineTo(p[0], p[1]) : ctx.moveTo(p[0], p[1])));
  ctx.stroke();
  ctx.restore();
}

type RoofCorners = ReturnType<typeof roofCorners>;

function drawGableX(ctx: CanvasRenderingContext2D, spec: RoofSpec, c: RoofCorners) {
  const { x, y, rx, baseZ, height, roofHex, wallHex } = spec;
  const r1 = P(x - rx, y, baseZ + height);
  const r2 = P(x + rx, y, baseZ + height);
  poly(ctx, [c.n, c.e, r2, r1], shade(roofHex, -44));
  poly(ctx, [c.w, c.s, r2, r1], shade(roofHex, -16));
  poly(ctx, [c.e, c.s, r2], wallHex ? shade(wallHex, -10) : shade(roofHex, -28));
  strokePolyline(ctx, [c.e, r2, c.s], shade(roofHex, -34), 1.4);
  return P(x, y, baseZ + height);
}

function drawGableY(ctx: CanvasRenderingContext2D, spec: RoofSpec, c: RoofCorners) {
  const { x, y, ry, baseZ, height, roofHex, wallHex } = spec;
  const r1 = P(x, y - ry, baseZ + height);
  const r2 = P(x, y + ry, baseZ + height);
  poly(ctx, [c.n, c.w, r2, r1], shade(roofHex, -48));
  poly(ctx, [r1, c.e, c.s, r2], roofHex);
  poly(ctx, [c.w, c.s, r2], wallHex ? shade(wallHex, -30) : shade(roofHex, -36));
  strokePolyline(ctx, [c.w, r2, c.s], shade(roofHex, -40), 1.4);
  return P(x, y, baseZ + height);
}

function drawHipRoof(ctx: CanvasRenderingContext2D, spec: RoofSpec, c: RoofCorners) {
  const { x, y, rx, ry, baseZ, height, roofHex } = spec;
  if (rx >= ry) {
    const r1 = P(x - rx * 0.48, y, baseZ + height);
    const r2 = P(x + rx * 0.48, y, baseZ + height);
    poly(ctx, [c.n, c.e, r2, r1], shade(roofHex, -42));
    poly(ctx, [c.n, c.w, r1], shade(roofHex, -50));
    poly(ctx, [c.w, c.s, r2, r1], shade(roofHex, -20));
    poly(ctx, [c.e, c.s, r2], roofHex);
  } else {
    const r1 = P(x, y - ry * 0.48, baseZ + height);
    const r2 = P(x, y + ry * 0.48, baseZ + height);
    poly(ctx, [c.n, c.w, r2, r1], shade(roofHex, -48));
    poly(ctx, [c.n, c.e, r1], shade(roofHex, -40));
    poly(ctx, [c.w, c.s, r2], shade(roofHex, -24));
    poly(ctx, [r1, c.e, c.s, r2], roofHex);
  }
  return P(x, y, baseZ + height);
}

function drawGambrelRoof(ctx: CanvasRenderingContext2D, spec: RoofSpec, c: RoofCorners) {
  const { x, y, rx, ry, baseZ, height, roofHex, wallHex } = spec;
  const mN1 = P(x - rx, y - ry * 0.56, baseZ + height * 0.62);
  const mN2 = P(x + rx, y - ry * 0.56, baseZ + height * 0.62);
  const mS1 = P(x - rx, y + ry * 0.56, baseZ + height * 0.62);
  const mS2 = P(x + rx, y + ry * 0.56, baseZ + height * 0.62);
  const r1 = P(x - rx, y, baseZ + height);
  const r2 = P(x + rx, y, baseZ + height);
  poly(ctx, [c.n, c.e, mN2, mN1], shade(roofHex, -48));
  poly(ctx, [mN1, mN2, r2, r1], shade(roofHex, -34));
  poly(ctx, [r1, r2, mS2, mS1], shade(roofHex, -8));
  poly(ctx, [mS1, mS2, c.s, c.w], shade(roofHex, -24));
  poly(ctx, [c.e, c.s, mS2, r2, mN2], wallHex ? shade(wallHex, -10) : shade(roofHex, -28));
  strokePolyline(ctx, [c.e, mN2, r2, mS2, c.s], shade(roofHex, -36), 1.3);
  return P(x, y, baseZ + height);
}

function drawMansardRoof(ctx: CanvasRenderingContext2D, spec: RoofSpec, c: RoofCorners, lodScale: number) {
  const { x, y, rx, ry, baseZ, height, roofHex, lit } = spec;
  const k = 0.58;
  const tn = P(x - rx * k, y - ry * k, baseZ + height);
  const te = P(x + rx * k, y - ry * k, baseZ + height);
  const ts = P(x + rx * k, y + ry * k, baseZ + height);
  const tw = P(x - rx * k, y + ry * k, baseZ + height);
  poly(ctx, [c.n, c.w, tw, tn], shade(roofHex, -50));
  poly(ctx, [c.n, c.e, te, tn], shade(roofHex, -40));
  poly(ctx, [c.w, c.s, ts, tw], shade(roofHex, -20));
  poly(ctx, [c.s, c.e, te, ts], shade(roofHex, -4));
  poly(ctx, [tn, te, ts, tw], shade(roofHex, 12));
  if (lodScale >= FACADE_LOD && rx >= 0.42) {
    const sk = 0.32;
    const z = baseZ + height + 0.5;
    if (lit) {
      const [gx, gy] = P(x, y, z);
      radialGlow(ctx, {x: gx, y: gy, rx: (rx + ry) * 18, ry: (rx + ry) * 9, color: '#ffe69a', alpha: 0.28});
    }
    poly(ctx, [P(x - rx * sk, y - ry * sk, z), P(x + rx * sk, y - ry * sk, z),
      P(x + rx * sk, y + ry * sk, z), P(x - rx * sk, y + ry * sk, z)],
      lit ? '#ffe69a' : '#8cb2c4', shade(roofHex, -24), 0.7);
  }
  return P(x, y, baseZ + height);
}

function drawSawtoothRoof(ctx: CanvasRenderingContext2D, spec: RoofSpec) {
  const { x, y, rx, ry, baseZ, height, roofHex, wallHex, lit } = spec;
  const bays = rx >= 0.65 ? 3 : 2;
  const dx = (2 * rx) / bays;
  const h = Math.max(7, Math.round(height * 0.78));
  const glass = lit ? '#ffe699' : '#96b7c9';
  for (let i = 0; i < bays; i++) {
    const x0 = x - rx + i * dx;
    const x1 = x0 + dx;
    const xp = x0 + dx * 0.74;
    poly(ctx, [P(x0, y - ry, baseZ), P(xp, y - ry, baseZ + h), P(xp, y + ry, baseZ + h), P(x0, y + ry, baseZ)], shade(roofHex, -14));
    poly(ctx, [P(xp, y - ry, baseZ + h), P(x1, y - ry, baseZ), P(x1, y + ry, baseZ), P(xp, y + ry, baseZ + h)], glass, shade(roofHex, -34), 0.7);
    if (lit) {
      const [gx, gy] = P((xp + x1) / 2, y, baseZ + h * 0.5);
      radialGlow(ctx, {x: gx, y: gy, rx: ry * 24, ry: ry * 12, color: glass, alpha: 0.24});
    }
    poly(ctx, [P(x0, y + ry, baseZ), P(x1, y + ry, baseZ), P(xp, y + ry, baseZ + h)], wallHex ? shade(wallHex, -30) : shade(roofHex, -32));
  }
  return P(x, y, baseZ + h);
}

function drawParapetBase(ctx: CanvasRenderingContext2D, spec: RoofSpec, c: RoofCorners, rim: string, ph: number) {
  const { x, y, rx, ry, baseZ, roofHex } = spec;
  const rn = P(x - rx, y - ry, baseZ + ph);
  const re = P(x + rx, y - ry, baseZ + ph);
  const rs = P(x + rx, y + ry, baseZ + ph);
  const rw = P(x - rx, y + ry, baseZ + ph);
  poly(ctx, [c.n, c.e, re, rn], shade(rim, -36));
  poly(ctx, [c.n, c.w, rw, rn], shade(rim, -42));
  poly(ctx, [P(x - rx * 0.86, y - ry * 0.86, baseZ + 1.5), P(x + rx * 0.86, y - ry * 0.86, baseZ + 1.5),
    P(x + rx * 0.86, y + ry * 0.86, baseZ + 1.5), P(x - rx * 0.86, y + ry * 0.86, baseZ + 1.5)], shade(roofHex, -22));
  poly(ctx, [c.w, c.s, rs, rw], shade(rim, -28));
  poly(ctx, [c.s, c.e, re, rs], shade(rim, -6));
  ctx.save();
  ctx.strokeStyle = shade(rim, 14);
  ctx.lineWidth = 1.4;
  ctx.beginPath();
  ctx.moveTo(rw[0], rw[1]); ctx.lineTo(rs[0], rs[1]); ctx.lineTo(re[0], re[1]);
  ctx.stroke();
  ctx.restore();
}

function drawParapetRoof(ctx: CanvasRenderingContext2D, spec: RoofSpec, c: RoofCorners) {
  const rim = spec.wallHex || '#ccc4b4';
  drawParapetBase(ctx, spec, c, rim, 3.6);
  return P(spec.x, spec.y, spec.baseZ + 4.6);
}

function drawBattlementsRoof(ctx: CanvasRenderingContext2D, spec: RoofSpec, c: RoofCorners) {
  const { x, y, rx, ry, baseZ, wallHex } = spec;
  const rim = wallHex || '#ccc4b4';
  const ph = 3.6;
  drawParapetBase(ctx, spec, c, rim, ph);
  const mCol = shade(rim, 4);
  const cnt = rx >= 0.45 ? 3 : 2;
  const mr = Math.min(0.075, rx * 0.14);
  const pts = [];
  for (let i = 0; i < cnt; i++) {
    const u = -0.72 + (i / (cnt - 1)) * 1.44;
    pts.push([x - rx + mr, y + ry * u], [x + rx * u, y - ry + mr], [x + rx * u, y + ry - mr], [x + rx - mr, y + ry * u]);
  }
  pts.sort((a, b) => (a[0] + a[1]) - (b[0] + b[1]));
  for (const [mx, my] of pts) box(ctx, { x: mx, y: my, z: baseZ + ph, rx: mr, ry: mr, tall: 3.6, colour: mCol });
  return P(x, y, baseZ + ph + 4);
}

function drawPyramidRoof(ctx: CanvasRenderingContext2D, spec: RoofSpec, c: RoofCorners) {
  const apex = P(spec.x, spec.y, spec.baseZ + spec.height);
  poly(ctx, [c.n, c.e, apex], shade(spec.roofHex, -40));
  poly(ctx, [c.n, c.w, apex], shade(spec.roofHex, -50));
  poly(ctx, [c.w, c.s, apex], shade(spec.roofHex, -20));
  poly(ctx, [c.s, c.e, apex], spec.roofHex);
  return apex;
}

export const ROOF_RENDERERS: Record<string, (ctx: CanvasRenderingContext2D, spec: RoofSpec, corners: RoofCorners, scale: number) => number[]> = {
  conical: (ctx, spec) => drawConicalRoof(ctx, spec),
  dome: (ctx, spec, c) => {
    poly(ctx, [c.n, c.e, c.s, c.w], shade(spec.wallHex || spec.roofHex, -12));
    return drawDome(ctx, { ...spec, rx: spec.rx * 0.88, ry: spec.ry * 0.88, baseZ: spec.baseZ + 1, finial: true });
  },
  gableX: drawGableX,
  gableY: drawGableY,
  hip: drawHipRoof,
  gambrel: drawGambrelRoof,
  mansard: drawMansardRoof,
  sawtooth: drawSawtoothRoof,
  parapet: drawParapetRoof,
  battlements: drawBattlementsRoof,
  pyramid: drawPyramidRoof,
};

export function drawRoof(ctx: CanvasRenderingContext2D, spec: RoofSpec, lodScale = 1) {
  const style = spec.style === true ? 'gableX' : (spec.style || 'pyramid');
  const c = roofCorners(spec.x, spec.y, spec.rx, spec.ry, spec.baseZ);
  const fn = ROOF_RENDERERS[style] || drawPyramidRoof;
  return fn(ctx, spec, c, lodScale);
}

export function drawBreachedRoof(ctx: CanvasRenderingContext2D, spec: RoofSpec, lodScale = 1) {
  const apex = drawRoof(ctx, spec, lodScale);
  const { x, y, rx, ry, baseZ, height, roofHex, seedKey = '', heavy = false } = spec;
  const rnd = prng(strSeed(seedKey + ':breach'));
  const side = rnd() > 0.5 ? 1 : -1;
  const cx = x + side * rx * (heavy ? 0.18 : 0.28);
  const cy = y + ry * (heavy ? 0.22 : 0.25);
  const cz = baseZ + height * (heavy ? 0.48 : 0.42);
  const sc = heavy ? 1.48 : 1.0;
  const hole = [
    P(cx - rx * 0.24 * sc, cy - ry * 0.18 * sc, cz + height * 0.18 * sc),
    P(cx + rx * 0.22 * sc, cy - ry * 0.10 * sc, cz + height * 0.08 * sc),
    P(cx + rx * 0.20 * sc, cy + ry * 0.25 * sc, cz - height * 0.18 * sc),
    P(cx - rx * 0.22 * sc, cy + ry * 0.22 * sc, cz - height * 0.12 * sc),
  ];
  poly(ctx, hole, '#262b30', shade(roofHex, -42), 1.15);
  ctx.save();
  ctx.strokeStyle = '#6c533c';
  ctx.lineWidth = heavy ? 1.7 : 1.4;
  ctx.lineCap = 'round';
  ctx.beginPath();
  ctx.moveTo(hole[0][0], hole[0][1]); ctx.lineTo(hole[2][0], hole[2][1]);
  ctx.moveTo(hole[1][0], hole[1][1]);
  ctx.lineTo(hole[1][0] * 0.35 + hole[3][0] * 0.65, hole[1][1] * 0.35 + hole[3][1] * 0.65);
  ctx.stroke();
  ctx.restore();
  return apex;
}

export function drawBlueprintCage(ctx: CanvasRenderingContext2D, spec: Position & { rx: number; ry: number; tall: number; t: number }, reducedMotion: boolean) {
  const { x, y, rx, ry, tall, t } = spec;
  const lift = tall + 14 + (reducedMotion ? 0 : Math.sin(t * 2.5) * 1.5);
  const b = [P(x - rx, y - ry, 0), P(x + rx, y - ry, 0), P(x + rx, y + ry, 0), P(x - rx, y + ry, 0)];
  const top = [P(x - rx, y - ry, lift), P(x + rx, y - ry, lift), P(x + rx, y + ry, lift), P(x - rx, y + ry, lift)];
  ctx.save();
  poly(ctx, top, 'rgba(130,210,255,.15)', 'rgba(140,220,255,.88)', 1.5);
  ctx.strokeStyle = 'rgba(140,220,255,.72)';
  ctx.lineWidth = 1.2;
  ctx.setLineDash([4, 3]);
  for (let i = 0; i < 4; i++) {
    ctx.beginPath(); ctx.moveTo(b[i][0], b[i][1]); ctx.lineTo(top[i][0], top[i][1]); ctx.stroke();
  }
  ctx.restore();
}
