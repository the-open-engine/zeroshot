/** Weathered ruins, hollow caved-in tops, cracks/vines, wild flora, rubble, mist, and crows. */
import type { Position, Ruins } from './layout/types.js';
import type { Compound } from './world-types.js';
import { box, faceAt, P, poly } from './iso-primitives.js';
import { prng, shade, strSeed } from './math.js';

interface RuinedTop extends Position { rx: number; ry: number; topZ: number; wallCol: string; seedKey: string }
interface CrackedWall extends Position { rx: number; ry: number; baseZ: number; tall: number; ruin: number; seedKey: string }
function drawBrokenRafters(ctx: CanvasRenderingContext2D, spec: RuinedTop, ir: number, drop: number, rnd: () => number) {
  const { x, y, rx, ry, topZ } = spec;
  ctx.strokeStyle = '#624b35';
  ctx.lineCap = 'round';
  ctx.lineWidth = Math.max(1.4, Math.min(3.2, rx * 1.45));
  const u1 = 0.24 + rnd() * 0.22;
  const r1a = P(x - rx * ir, y - ry * ir + ry * 2 * ir * u1, topZ + 0.5);
  const r1b = P(x + rx * ir * 0.92, y - ry * ir + ry * 2 * ir * (u1 + 0.14), topZ - 1.5);
  ctx.beginPath(); ctx.moveTo(r1a[0], r1a[1]); ctx.lineTo(r1b[0], r1b[1]); ctx.stroke();
  const u2 = 0.58 + rnd() * 0.22;
  const r2a = P(x - rx * ir, y - ry * ir + ry * 2 * ir * u2, topZ + 1);
  const r2b = P(x + rx * ir * (0.05 + rnd() * 0.28), y - ry * ir + ry * 2 * ir * (u2 - 0.08), topZ - drop * 0.38);
  ctx.beginPath(); ctx.moveTo(r2a[0], r2a[1]); ctx.lineTo(r2b[0], r2b[1]); ctx.stroke();
}

function drawRuinedCavity(ctx: CanvasRenderingContext2D, spec: RuinedTop, ir: number, drop: number, rnd: () => number) {
  const { x, y, rx, ry, topZ, wallCol } = spec;
  const iN = P(x - rx * ir, y - ry * ir, topZ);
  const iE = P(x + rx * ir, y - ry * ir, topZ);
  const iS = P(x + rx * ir, y + ry * ir, topZ);
  const iW = P(x - rx * ir, y + ry * ir, topZ);
  const fN = P(x - rx * ir, y - ry * ir, topZ - drop);
  const fE = P(x + rx * ir, y - ry * ir, topZ - drop);
  const fW = P(x - rx * ir, y + ry * ir, topZ - drop);
  ctx.save();
  ctx.beginPath();
  ctx.moveTo(iN[0], iN[1]); ctx.lineTo(iE[0], iE[1]); ctx.lineTo(iS[0], iS[1]); ctx.lineTo(iW[0], iW[1]);
  ctx.closePath();
  ctx.clip();
  poly(ctx, [iN, iE, iS, iW], '#2b3034');
  poly(ctx, [iN, iW, fW, fN], shade(wallCol, -48));
  poly(ctx, [iN, iE, fE, fN], shade(wallCol, -70));
  ctx.strokeStyle = 'rgba(26,30,34,.35)';
  ctx.lineWidth = 1;
  ctx.beginPath(); ctx.moveTo(iN[0], iN[1]); ctx.lineTo(fN[0], fN[1]); ctx.stroke();
  const fc = P(x + (rnd() - 0.5) * rx * 0.4, y + (rnd() - 0.5) * ry * 0.4, topZ - drop * 0.72);
  ctx.fillStyle = shade(wallCol, -52);
  ctx.fillRect(fc[0] - 3, fc[1] - 1, 5, 3);
  if (rx >= 0.45) {
    ctx.fillStyle = '#3c6e3d';
    ctx.beginPath(); ctx.arc(fc[0] + 4, fc[1] - 1, Math.min(4.2, 2 + rx * 1.4), 0, 7); ctx.fill();
  }
  drawBrokenRafters(ctx, spec, ir, drop, rnd);
  ctx.restore();
  poly(ctx, [iN, iE, iS, iW], null, 'rgba(42,46,50,.42)', 0.9);
}

function parapetBlockSpec(edge: string, spec: RuinedTop, geom: { thickX: number; thickY: number; bh: number; }, u: number, span: number) {
  const { x, y, rx, ry, topZ, wallCol } = spec;
  const { thickX, thickY, bh } = geom;
  if (edge === 'NW') return { x: x - rx + thickX, y: y - ry + ry * 2 * u, z: topZ, rx: thickX, ry: ry * span * 2, tall: bh, colour: wallCol };
  if (edge === 'NE') return { x: x - rx + rx * 2 * u, y: y - ry + thickY, z: topZ, rx: rx * span * 2, ry: thickY, tall: bh, colour: wallCol };
  if (edge === 'WS') return { x: x - rx + rx * 2 * u, y: y + ry - thickY, z: topZ, rx: rx * span * 2, ry: thickY, tall: bh, colour: wallCol };
  return { x: x + rx - thickX, y: y - ry + ry * 2 * u, z: topZ, rx: thickX, ry: ry * span * 2, tall: bh, colour: wallCol };
}

export function drawRuinedTop(ctx: CanvasRenderingContext2D, spec: RuinedTop) {
  const { x, y, rx, ry, topZ, wallCol, seedKey } = spec;
  const rnd = prng(strSeed(seedKey + ':ruintop'));
  poly(ctx, [P(x - rx, y - ry, topZ), P(x + rx, y - ry, topZ), P(x + rx, y + ry, topZ), P(x - rx, y + ry, topZ)], shade(wallCol, -12));
  const ir = rx >= 1.1 ? 0.80 : 0.72;
  const drop = Math.min(24, Math.max(7, (rx + ry) * 6.5));
  drawRuinedCavity(ctx, spec, ir, drop, rnd);
  const thickX = Math.max(0.055, rx * (1 - ir) * 0.78);
  const thickY = Math.max(0.055, ry * (1 - ir) * 0.78);
  const scaleH = 0.72 + Math.min(1.5, rx * 0.6);
  const segs = rx >= 1.1 ? 4 : 3;
  for (const edge of ['NE', 'NW', 'WS', 'SE']) {
    for (let i = 0; i < segs; i++) {
      if (rnd() < 0.36) continue;
      const u = (i + 0.5) / segs;
      const span = 0.40 / segs * (0.72 + rnd() * 0.42);
      const boost = (i === 0 || i === segs - 1) ? 1.3 : 0.85;
      const bh = Math.max(2.5, (2.6 + rnd() * 5.6) * scaleH * boost);
      box(ctx, parapetBlockSpec(edge, spec, { thickX, thickY, bh }, u, span));
    }
  }
  return P(x, y, topZ + 8 * scaleH);
}

export function drawRuinedCylinderTop(ctx: CanvasRenderingContext2D, spec: RuinedTop) {
  const { x, y, rx, ry, topZ, wallCol, seedKey } = spec;
  const rnd = prng(strSeed(seedKey + ':ruincyl'));
  const [sx, sy] = P(x, y, topZ);
  const erx = rx * 38;
  const ery = ry * 19;
  ctx.save();
  ctx.fillStyle = shade(wallCol, -12);
  ctx.beginPath(); ctx.ellipse(sx, sy, erx, ery, 0, 0, 7); ctx.fill();
  ctx.fillStyle = '#2a2f34';
  ctx.beginPath(); ctx.ellipse(sx, sy, erx * 0.72, ery * 0.72, 0, 0, 7); ctx.fill();
  ctx.strokeStyle = '#624b35';
  ctx.lineWidth = Math.max(1.3, rx * 2.2);
  ctx.lineCap = 'round';
  ctx.beginPath();
  ctx.moveTo(sx - erx * 0.65, sy - ery * 0.15);
  ctx.lineTo(sx + erx * 0.55, sy + ery * 0.2);
  ctx.stroke();
  for (let i = 0; i < 6; i++) {
    if (rnd() < 0.32) continue;
    const a0 = (i / 6) * Math.PI * 2;
    const a1 = ((i + 0.65) / 6) * Math.PI * 2;
    const th = (3 + rnd() * 6) * (0.75 + rx * 0.8);
    const p0 = [sx + Math.cos(a0) * erx * 0.94, sy + Math.sin(a0) * ery * 0.94];
    const p1 = [sx + Math.cos(a1) * erx * 0.94, sy + Math.sin(a1) * ery * 0.94];
    const mid = (a0 + a1) * 0.5;
    const shadeBy = Math.sin(mid) < 0 ? -36 : (Math.cos(mid) < 0 ? -24 : -8);
    poly(ctx, [p0, p1, [p1[0], p1[1] - th], [p0[0], p0[1] - th * (0.6 + rnd() * 0.4)]], shade(wallCol, shadeBy));
  }
  ctx.restore();
  return [sx, sy - 8];
}

function drawAshlarCourses(ctx: CanvasRenderingContext2D, spec: CrackedWall, rnd: () => number) {
  const { x, y, rx, ry, baseZ, tall, ruin } = spec;
  const E = [x + rx, y - ry];
  const S = [x + rx, y + ry];
  const W = [x - rx, y + ry];
  ctx.strokeStyle = `rgba(54,58,60,${(0.11 + ruin * 0.1).toFixed(2)})`;
  ctx.lineWidth = 0.9;
  const rows = Math.max(3, Math.floor(tall / 14));
  for (let r = 1; r < rows; r++) {
    const z = baseZ + (tall * r) / rows;
    const pW = faceAt(W, S, 0, z);
    const pS = faceAt(W, S, 1, z);
    const pE = faceAt(S, E, 1, z);
    ctx.beginPath(); ctx.moveTo(pW[0], pW[1]); ctx.lineTo(pS[0], pS[1]); ctx.lineTo(pE[0], pE[1]); ctx.stroke();
  }
  for (let m = 0; m < 5; m++) {
    const face = m % 2;
    const u = 0.1 + rnd() * 0.72;
    const z = baseZ + 6 + rnd() * (tall - 16);
    const a = face === 0 ? W : S;
    const b = face === 0 ? S : E;
    poly(ctx, [faceAt(a, b, u, z), faceAt(a, b, u + 0.09, z), faceAt(a, b, u + 0.09, z + 5.5), faceAt(a, b, u, z + 5.5)],
      face === 0 ? 'rgba(48,52,55,.32)' : 'rgba(66,70,72,.26)');
  }
}

function ivyEndpoints(spec: CrackedWall, opts: { i: number; fromBase: boolean; rnd: () => number; }) {
  const { x, y, rx, ry, baseZ, tall, ruin } = spec;
  const { i, fromBase, rnd } = opts;
  const face = i % 2;
  const vu = 0.14 + rnd() * 0.72;
  const span = tall * (fromBase ? (0.28 + rnd() * 0.34) : (0.36 + rnd() * 0.44 * ruin));
  const vx = face === 0 ? x - rx + rx * 2 * vu : x + rx;
  const vy = face === 0 ? y + ry : y + ry - ry * 2 * vu;
  const z0 = fromBase ? baseZ : baseZ + tall - 1;
  const dir = fromBase ? 1 : -1;
  return [P(vx, vy, z0), P(vx, vy, z0 + dir * span * 0.48), P(vx, vy, z0 + dir * span)];
}

function drawSingleIvyTendril(ctx: CanvasRenderingContext2D, spec: CrackedWall, opts: { i: number; big: boolean; fromBase: boolean; rnd: () => number; }) {
  const { i, big } = opts;
  const [p0, p1, p2] = ivyEndpoints(spec, opts);
  const sway = (i % 2 ? 1 : -1) * (big ? 4.2 : 2.5);
  ctx.strokeStyle = '#2c5b31';
  ctx.lineWidth = big ? 2.0 : 1.55;
  ctx.beginPath(); ctx.moveTo(p0[0], p0[1]); ctx.lineTo(p1[0] + sway, p1[1]); ctx.lineTo(p2[0], p2[1]); ctx.stroke();
  const leafS = big ? 4.2 : 3.0;
  ctx.fillStyle = '#386f3b';
  ctx.fillRect(p0[0] - leafS * 0.6, p0[1] - 1, leafS, leafS * 0.75);
  ctx.fillStyle = '#4d8a4b';
  ctx.fillRect(p1[0] + sway - leafS * 0.5, p1[1] - 1.5, leafS, leafS * 0.75);
  if (big) ctx.fillRect(p2[0] - leafS * 0.4, p2[1] - 1, leafS * 0.85, leafS * 0.7);
}

function drawWallCrackLines(ctx: CanvasRenderingContext2D, spec: CrackedWall, big: boolean, rnd: () => number) {
  const { x, y, rx, ry, baseZ, tall, ruin } = spec;
  const cracks = big ? 2 : 1;
  ctx.strokeStyle = `rgba(42,46,50,${(0.32 + ruin * 0.36).toFixed(2)})`;
  ctx.lineWidth = big ? 1.35 : 1.05;
  for (let c = 0; c < cracks; c++) {
    const u = 0.2 + rnd() * 0.58;
    const pt = (uu: number, zz: number|undefined) => (c % 2 === 0 ? P(x - rx + rx * 2 * uu, y + ry, zz) : P(x + rx, y + ry - ry * 2 * uu, zz));
    const cTop = pt(u, baseZ + tall * (0.74 + rnd() * 0.22));
    const cMid = pt(u + (rnd() - 0.5) * 0.11, baseZ + tall * 0.45);
    const cBot = pt(u + (rnd() - 0.5) * 0.15, baseZ + tall * 0.15);
    ctx.beginPath(); ctx.moveTo(cTop[0], cTop[1]); ctx.lineTo(cMid[0], cMid[1]); ctx.lineTo(cBot[0], cBot[1]); ctx.stroke();
  }
}

export function drawWallCracksAndVines(ctx: CanvasRenderingContext2D, spec: CrackedWall) {
  const { rx, tall, ruin, seedKey } = spec;
  if (ruin < 0.28 || tall < 8) return;
  const rnd = prng(strSeed(seedKey + ':crackvine'));
  const big = tall >= 36 && rx >= 1.1;
  ctx.save();
  ctx.lineCap = 'round';
  if (big && ruin >= 0.45) drawAshlarCourses(ctx, spec, rnd);
  drawWallCrackLines(ctx, spec, big, rnd);
  if (ruin >= 0.45) {
    const tendrils = big ? Math.round(4 + ruin * 3) : Math.round(1 + ruin * 2);
    for (let i = 0; i < tendrils; i++) drawSingleIvyTendril(ctx, spec, { i, big, fromBase: big && i >= tendrils - 2, rnd });
  }
  ctx.restore();
}

const FLORA_DRAWERS: Record<string, (ctx: CanvasRenderingContext2D, sx: number, sy: number, scale: number) => void> = {
  bush(ctx: CanvasRenderingContext2D, sx: number, sy: number, s: number) {
    ctx.fillStyle = '#336236'; ctx.beginPath(); ctx.arc(sx - 4 * s, sy - 4 * s, 5.2 * s, 0, 7); ctx.fill();
    ctx.fillStyle = '#427841'; ctx.beginPath(); ctx.arc(sx + 3 * s, sy - 5 * s, 5.5 * s, 0, 7); ctx.fill();
    ctx.fillStyle = '#548f4d'; ctx.beginPath(); ctx.arc(sx - 0.5 * s, sy - 8 * s, 4.4 * s, 0, 7); ctx.fill();
  },
  snag(ctx: CanvasRenderingContext2D, sx: number, sy: number, s: number) {
    ctx.strokeStyle = '#5e4b3a'; ctx.lineCap = 'round'; ctx.lineWidth = 2.2 * s;
    ctx.beginPath(); ctx.moveTo(sx, sy); ctx.lineTo(sx - 1 * s, sy - 14 * s); ctx.stroke();
    ctx.lineWidth = 1.4 * s;
    ctx.beginPath();
    ctx.moveTo(sx - 0.6 * s, sy - 8 * s); ctx.lineTo(sx - 7 * s, sy - 14 * s);
    ctx.moveTo(sx - 1 * s, sy - 11 * s); ctx.lineTo(sx + 6 * s, sy - 17 * s);
    ctx.moveTo(sx - 1 * s, sy - 14 * s); ctx.lineTo(sx - 4 * s, sy - 20 * s);
    ctx.stroke();
  },
  pine(ctx: CanvasRenderingContext2D, sx: number, sy: number, s: number) {
    ctx.fillStyle = '#5f4229'; ctx.fillRect(sx - 1.4 * s, sy - 7 * s, 2.8 * s, 7 * s);
    poly(ctx, [[sx - 9 * s, sy - 6 * s], [sx + 9 * s, sy - 6 * s], [sx, sy - 24 * s]], '#2e6036');
    poly(ctx, [[sx - 6.8 * s, sy - 16 * s], [sx + 6.8 * s, sy - 16 * s], [sx, sy - 31 * s]], '#3d7441');
  },
  sapling(ctx: CanvasRenderingContext2D, sx: number, sy: number, s: number) {
    ctx.fillStyle = '#62442a'; ctx.fillRect(sx - 1.3 * s, sy - 9 * s, 2.6 * s, 9 * s);
    ctx.fillStyle = '#366838'; ctx.beginPath(); ctx.arc(sx - 3.5 * s, sy - 13 * s, 6.2 * s, 0, 7); ctx.arc(sx + 4 * s, sy - 12 * s, 5.5 * s, 0, 7); ctx.fill();
    ctx.fillStyle = '#4b864a'; ctx.beginPath(); ctx.arc(sx, sy - 17 * s, 6.6 * s, 0, 7); ctx.fill();
  },
};

export function drawWildFlora(ctx: CanvasRenderingContext2D, item: Ruins['wildFlora'][number]) {
  const [sx, sy] = P(item.x, item.y, 0);
  ctx.save();
  ctx.fillStyle = 'rgba(0,0,0,.15)';
  ctx.beginPath(); ctx.ellipse(sx, sy + 1, 7 * item.scale, 3.2 * item.scale, 0, 0, 7); ctx.fill();
  (FLORA_DRAWERS[item.kind] || FLORA_DRAWERS.sapling)(ctx, sx, sy, item.scale);
  ctx.restore();
}

export function drawRubbleStone(ctx: CanvasRenderingContext2D, item: Ruins['rubble'][number]) {
  const [sx, sy] = P(item.x, item.y, 0);
  ctx.fillStyle = 'rgba(0,0,0,.18)';
  ctx.beginPath(); ctx.ellipse(sx + 1, sy + 1, 5.5, 2.6, 0, 0, 7); ctx.fill();
  box(ctx, { x: item.x, y: item.y, z: 0, rx: item.s, ry: item.s * 0.82, tall: item.h, colour: item.tone });
}

export function drawRuinMist(ctx: CanvasRenderingContext2D, comp: Compound, t: number, reducedMotion: boolean) {
  const ruin = comp.ruin || 0;
  if (ruin < 0.5) return;
  const k = Math.min(1, (ruin - 0.5) / 0.5);
  const [px, py] = P(comp.cx, comp.cy, 6);
  const baseR = 95 + comp.maturity * 120;
  const seed = strSeed(comp.f.factory + ':mist');
  ctx.save();
  for (let i = 0; i < 3; i++) {
    const drift = reducedMotion ? 0 : Math.sin(t * 0.25 + i * 2.1 + seed * 0.01) * 18;
    const ox = px + (i - 1) * baseR * 0.42 + drift;
    const oy = py + (i === 1 ? -12 : 10);
    const rad = baseR * (0.62 + (i % 2) * 0.18);
    const grad = ctx.createRadialGradient(ox, oy, rad * 0.1, ox, oy, rad);
    const alpha = Number((0.11 + k * 0.14).toFixed(3));
    grad.addColorStop(0, `rgba(226,238,236,${alpha})`);
    grad.addColorStop(0.55, `rgba(218,232,230,${(alpha * 0.45).toFixed(3)})`);
    grad.addColorStop(1, 'rgba(218,232,230,0)');
    ctx.fillStyle = grad;
    ctx.beginPath(); ctx.ellipse(ox, oy, rad, rad * 0.48, 0, 0, 7); ctx.fill();
  }
  ctx.restore();
}

export function drawRuinCrows(ctx: CanvasRenderingContext2D, comp: Compound, t: number, reducedMotion: boolean) {
  const ruin = comp.ruin || 0;
  if (ruin < 0.7) return;
  const seed = strSeed(comp.f.factory + ':crows');
  const alt = 72 + comp.maturity * 86;
  ctx.save();
  ctx.strokeStyle = '#252b31';
  ctx.lineWidth = 1.45;
  ctx.lineCap = 'round';
  for (let i = 0; i < 3; i++) {
    const ang = (reducedMotion ? 0.8 : t * (0.42 + i * 0.06)) + i * 2.09 + (seed % 7);
    const rad = 1.6 + comp.maturity * 1.4 + i * 0.45;
    const [bx, by] = P(comp.cx + Math.cos(ang) * rad, comp.cy + Math.sin(ang) * rad, alt + i * 11);
    const flap = reducedMotion ? 1.5 : Math.sin(t * 9 + i * 2.3) * 2.4;
    ctx.beginPath();
    ctx.moveTo(bx - 4.5, by - flap); ctx.quadraticCurveTo(bx - 1.8, by - 2.2, bx, by);
    ctx.quadraticCurveTo(bx + 1.8, by - 2.2, bx + 4.5, by - flap);
    ctx.stroke();
  }
  ctx.restore();
}
