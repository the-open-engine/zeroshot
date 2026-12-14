/** Oriented 3D isometric parked yard carts. */
import { groundShadow } from './lighting/index';
import type { Compound, RenderEnv } from './world-types.js';
import { TONE } from './constants.js';
import { P, poly } from './iso-primitives.js';
import { shade } from './math.js';

export interface CartFrame {
  vx: number;
  vy: number;
  fx: number;
  fy: number;
  rx: number;
  ry: number;
  df: number;
  dr: number;
  nearSide: 1 | -1;
  nearEnd: 1 | -1;
  pt(u: number, v: number, z?: number): [number, number];
}

export function makeCartFrame(vx: number, vy: number, dx = 0.707, dy = -0.707): CartFrame {
  const len = Math.hypot(dx, dy) || 1;
  const fx = dx / len, fy = dy / len;
  const rx = -fy, ry = fx;
  const df = fx + fy, dr = rx + ry;
  return {
    vx, vy, fx, fy, rx, ry, df, dr,
    nearSide: dr >= 0 ? 1 : -1,
    nearEnd: df >= 0 ? 1 : -1,
    pt: (u: number, v: number, z = 0) => P(vx + fx * u + rx * v, vy + fy * u + ry * v, z),
  };
}

function faceShade(nx: number, ny: number) {
  return Math.round(-22 + (nx * 0.82 - ny * 0.57) * 14);
}

function drawOrientedQuad(
  ctx: CanvasRenderingContext2D,
  pts: number[][],
  fill: string,
  stroke: string | null = 'rgba(48,34,20,.38)',
  lw = 0.65,
) {
  poly(ctx, pts, fill, stroke, lw);
}

interface OrientedBoxSpec {
  u0: number; u1: number; v0: number; v1: number; z0: number; z1: number;
  colour: string; flare?: number; stroke?: string | null;
}

export function drawOrientedBox(ctx: CanvasRenderingContext2D, f: CartFrame, spec: OrientedBoxSpec) {
  const { u0, u1, v0, v1, z0, z1, colour, flare = 0, stroke = 'rgba(52,36,20,.42)' } = spec;
  const tv0 = v0 - flare, tv1 = v1 + flare;
  const b = (u: number, v: number) => f.pt(u, v, z0);
  const t = (u: number, v: number) => f.pt(u, v, z1);
  const sideV = f.nearSide > 0 ? v1 : v0;
  const sideTV = f.nearSide > 0 ? tv1 : tv0;
  const sideCol = shade(colour, faceShade(f.rx * f.nearSide, f.ry * f.nearSide));
  const endU = f.nearEnd > 0 ? u1 : u0;
  const endCol = shade(colour, faceShade(f.fx * f.nearEnd, f.fy * f.nearEnd));
  const sideFace = [b(u0, sideV), b(u1, sideV), t(u1, sideTV), t(u0, sideTV)];
  const endFace = [b(endU, v0), b(endU, v1), t(endU, tv1), t(endU, tv0)];
  if (Math.abs(f.dr) < Math.abs(f.df)) {
    drawOrientedQuad(ctx, sideFace, sideCol, stroke);
    drawOrientedQuad(ctx, endFace, endCol, stroke);
  } else {
    drawOrientedQuad(ctx, endFace, endCol, stroke);
    drawOrientedQuad(ctx, sideFace, sideCol, stroke);
  }
  drawOrientedQuad(ctx, [t(u0, tv0), t(u1, tv0), t(u1, tv1), t(u0, tv1)], shade(colour, 6), stroke);
}

export function drawIsoWheel(
  ctx: CanvasRenderingContext2D,
  f: CartFrame,
  spec: { u: number; v: number; z: number; rU: number; rZ: number; spin: number },
) {
  const { u, v, z, rU, rZ, spin } = spec;
  const ring = (scale: number) => {
    ctx.beginPath();
    for (let k = 0; k <= 12; k++) {
      const a = (k / 12) * Math.PI * 2;
      const [px, py] = f.pt(u + Math.cos(a) * rU * scale, v, z + Math.sin(a) * rZ * scale);
      if (k === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
    }
    ctx.closePath();
  };
  ctx.save();
  ring(1);
  ctx.fillStyle = 'rgba(42,32,22,.22)';
  ctx.fill();
  ctx.strokeStyle = '#332920';
  ctx.lineWidth = 1.45;
  ctx.stroke();
  ring(0.78);
  ctx.strokeStyle = '#8b6036';
  ctx.lineWidth = 0.85;
  ctx.stroke();
  ctx.strokeStyle = '#6e4926';
  ctx.lineWidth = 0.78;
  ctx.beginPath();
  for (let k = 0; k < 4; k++) {
    const a = spin + (k * Math.PI) / 4;
    const [x1, y1] = f.pt(u + Math.cos(a) * rU * 0.76, v, z + Math.sin(a) * rZ * 0.76);
    const [x2, y2] = f.pt(u - Math.cos(a) * rU * 0.76, v, z - Math.sin(a) * rZ * 0.76);
    ctx.moveTo(x1, y1); ctx.lineTo(x2, y2);
  }
  ctx.stroke();
  const [hx, hy] = f.pt(u, v, z);
  ctx.fillStyle = '#3c3024';
  ctx.beginPath(); ctx.arc(hx, hy, 1.35, 0, Math.PI * 2); ctx.fill();
  ctx.fillStyle = '#d6b268';
  ctx.beginPath(); ctx.arc(hx - 0.25, hy - 0.3, 0.55, 0, Math.PI * 2); ctx.fill();
  ctx.restore();
}

export function drawAoeQueuedCart(env: RenderEnv, cart: Compound['carts'][number]) {
  const { ctx } = env;
  const { x, y, n, priorityRank } = cart;
  const ang = -0.18 + (((n * 37) % 9) - 4) * 0.065;
  const f = makeCartFrame(x, y, Math.cos(ang), Math.sin(ang));
  groundShadow(ctx, {x: cart.x, y: cart.y, rx: 0.3, ry: 0.3, height: 9});
  const drawShafts = () => {
    ctx.save();
    ctx.strokeStyle = '#6f4c2a';
    ctx.lineWidth = 1.2;
    ctx.lineCap = 'round';
    for (const side of [-0.09, 0.09]) {
      const [ax, ay] = f.pt(0.14, side, 3.2);
      const [bx, by] = f.pt(0.33, side * 0.88, 0.5);
      ctx.beginPath(); ctx.moveTo(ax, ay); ctx.lineTo(bx, by); ctx.stroke();
    }
    ctx.restore();
  };
  if (f.df < 0) drawShafts();
  drawIsoWheel(ctx, f, { u: -0.02, v: f.nearSide * -0.15, z: 3.3, rU: 0.098, rZ: 3.3, spin: n * 0.7 });
  drawOrientedBox(ctx, f, { u0: -0.22, u1: 0.15, v0: -0.135, v1: 0.135, z0: 2.5, z1: 6.2, colour: '#9f7644', flare: 0.015 });
  ctx.save();
  ctx.strokeStyle = 'rgba(58,38,20,.46)';
  ctx.lineWidth = 0.85;
  for (const su of [-0.17, -0.04, 0.09]) {
    const [p0x, p0y] = f.pt(su, f.nearSide * 0.135, 2.5);
    const [p1x, p1y] = f.pt(su, f.nearSide * 0.148, 6.2);
    ctx.beginPath(); ctx.moveTo(p0x, p0y); ctx.lineTo(p1x, p1y); ctx.stroke();
  }
  ctx.restore();
  drawOrientedBox(ctx, f, { u0: -0.17, u1: -0.02, v0: -0.10, v1: 0.09, z0: 6.1, z1: 9.0, colour: '#c79a58' });
  drawOrientedBox(ctx, f, { u0: 0.00, u1: 0.11, v0: -0.09, v1: 0.09, z0: 6.1, z1: 8.2, colour: '#e2d7be' });
  drawIsoWheel(ctx, f, { u: -0.02, v: f.nearSide * 0.15, z: 3.3, rU: 0.098, rZ: 3.3, spin: n * 0.7 });
  if (f.df >= 0) drawShafts();
  if (priorityRank === 0 || priorityRank === 1) {
    const base = f.pt(-0.18, f.nearSide * 0.11, 6.0);
    const tip = f.pt(-0.18, f.nearSide * 0.11, 18.5);
    ctx.save();
    ctx.strokeStyle = '#3a3026'; ctx.lineWidth = 1.35;
    ctx.beginPath(); ctx.moveTo(base[0], base[1]); ctx.lineTo(tip[0], tip[1]); ctx.stroke();
    const flagCol = priorityRank === 0 ? TONE.bad : TONE.warn;
    poly(ctx, [tip, [tip[0] + 10.5, tip[1] + 1.8], [tip[0] + 7.5, tip[1] + 3.6], [tip[0] + 10.5, tip[1] + 5.4], [tip[0], tip[1] + 6.0]], flagCol, shade(flagCol, -28), 0.6);
    ctx.restore();
  }
}
