/** Defensive town walls/bastions and industrial factory hallmarks (smoke, gear, stacks, gantry). */
import type { Circle } from './layout/types.js';
import type { Compound, DrawItem, RenderEnv } from './world-types.js';
import { PALETTES } from './constants.js';
import { drawConicalRoof, drawDome, withIsoWallPlane } from './iso-facades.js';
import { box, cylinder, P } from './iso-primitives.js';
import { prng, shade, strSeed, townWallR, wallCornerOffsets, weatherHex } from './math.js';
import { drawRoof } from './render-roofs.js';
import { drawRuinedCylinderTop, drawRuinedTop, drawWallCracksAndVines } from './render-ruins.js';

export function drawSmoke(ctx: CanvasRenderingContext2D, p: number[], t: number, seed: number, reducedMotion: boolean) {
  for (let k = 0; k < 4; k++) {
    const age = reducedMotion ? k / 4 : ((t * 0.3 + k / 4 + seed * 0.37) % 1);
    ctx.fillStyle = 'rgba(248,247,242,' + (0.52 * (1 - age)).toFixed(2) + ')';
    ctx.beginPath(); ctx.arc(p[0] + Math.sin(age * 5 + k) * 5, p[1] - age * 40, 3.8 + age * 7.5, 0, 7); ctx.fill();
  }
}

export function drawFactoryGear(ctx: CanvasRenderingContext2D, spec: { x: number; y: number; z: number; angle: number; active: boolean; size: number; }) {
  const { x, y, z, angle, active, size = 9 } = spec;
  withIsoWallPlane(ctx, { x, y, z, angle }, () => {
    const innerR = size * 0.76;
    const outerR = size * 1.18;
    ctx.fillStyle = active ? '#524940' : '#585c60';
    ctx.beginPath(); ctx.arc(0, 0, size * 0.92, 0, Math.PI * 2); ctx.fill();
    for (let i = 0; i < 8; i++) {
      ctx.rotate((Math.PI * 2) / 8);
      ctx.fillStyle = active ? '#e4b84c' : '#9c927d';
      ctx.fillRect(innerR, -size * 0.16, outerR - innerR, size * 0.32);
    }
    ctx.fillStyle = active ? '#d4a23a' : '#8d8472'; ctx.strokeStyle = '#473c30'; ctx.lineWidth = 1.3;
    ctx.beginPath(); ctx.arc(0, 0, innerR, 0, Math.PI * 2); ctx.fill(); ctx.stroke();
    ctx.fillStyle = '#3f362c'; ctx.beginPath(); ctx.arc(0, 0, size * 0.34, 0, 7); ctx.fill();
    ctx.fillStyle = active ? '#ffe28c' : '#b8b09c'; ctx.beginPath(); ctx.arc(0, 0, size * 0.16, 0, 7); ctx.fill();
  });
}

export function drawFactoryStack(ctx: CanvasRenderingContext2D, spec: { x: number; y: number; baseZ: number; height: number; r: number; dorm: number; active: boolean; stalled: boolean; t: number; seed: number; }, reducedMotion: boolean, lodScale: number) {
  const { x, y, baseZ, height, r, dorm, active, stalled, t, seed } = spec;
  const brick = stalled ? '#8b8b86' : weatherHex('#a85d44', dorm, '#7d7f78', 0.8);
  const band = stalled ? '#b4b4ae' : weatherHex('#e6dcc4', dorm, '#a2a79e', 0.8);
  const lowH = Math.round(height * 0.55);
  cylinder(ctx, { x, y, z: baseZ, rx: r * 1.18, ry: r * 1.18, tall: lowH, colour: brick, bandHex: '#6b3e2e' }, lodScale);
  cylinder(ctx, { x, y, z: baseZ + lowH, rx: r, ry: r, tall: height - lowH, colour: shade(brick, 8), bandHex: '#734433' }, lodScale);
  cylinder(ctx, { x, y, z: baseZ + lowH - 2, rx: r * 1.22, ry: r * 1.22, tall: 3.2, colour: '#464a4f', bandHex: '#2f3337' }, lodScale);
  cylinder(ctx, { x, y, z: baseZ + height - 11, rx: r * 1.06, ry: r * 1.06, tall: 4.5, colour: band, bandHex: '#9e9788' }, lodScale);
  cylinder(ctx, { x, y, z: baseZ + height - 3, rx: r * 1.24, ry: r * 1.24, tall: 4.5, colour: '#464a4f', bandHex: '#2e3136' }, lodScale);
  const mouth = P(x, y, baseZ + height + 3);
  if (active) {
    for (let k = 0; k < 5; k++) {
      const age = reducedMotion ? k / 5 : ((t * 0.26 + k / 5 + seed * 0.29) % 1);
      ctx.fillStyle = `rgba(250,248,242,${(0.68 * (1 - age)).toFixed(2)})`;
      ctx.beginPath(); ctx.arc(mouth[0] + Math.sin(age * 5 + k) * 7 + age * 14, mouth[1] - age * 62, 5.2 + age * 11, 0, 7); ctx.fill();
    }
  } else if (!stalled) {
    for (let k = 0; k < 3; k++) {
      const age = reducedMotion ? k / 3 : ((t * 0.16 + k / 3 + seed * 0.31) % 1);
      ctx.fillStyle = `rgba(238,240,236,${(0.32 * (1 - age)).toFixed(2)})`;
      ctx.beginPath(); ctx.arc(mouth[0] + Math.sin(age * 4 + k) * 4 + age * 8, mouth[1] - age * 32, 3.2 + age * 5.5, 0, 7); ctx.fill();
    }
  }
}

export function drawFactoryGantry(ctx: CanvasRenderingContext2D, spec: { x: number; y: number; h: number; dorm: number; active: boolean; t: number; }, reducedMotion: boolean) {
  const { x, y, h, dorm, active, t } = spec;
  const iron = weatherHex('#484f56', dorm, '#5c6260', 0.75);
  const hi = weatherHex('#6d767e', dorm, '#747a78', 0.75);
  box(ctx, { x, y, z: 0, rx: 0.36, ry: 0.36, tall: 3.5, shadow: h + 4, colour: '#7c786e' });
  const b1 = P(x - 0.22, y + 0.22, 3);
  const b2 = P(x + 0.22, y - 0.22, 3);
  const top = P(x, y, h);
  const jib = P(x + 1.05, y + 0.55, h + 4);
  const back = P(x - 0.42, y - 0.22, h - 2);
  ctx.save(); ctx.lineCap = 'round'; ctx.lineJoin = 'round';
  ctx.strokeStyle = iron; ctx.lineWidth = 3.2;
  ctx.beginPath(); ctx.moveTo(...b1); ctx.lineTo(...top); ctx.moveTo(...b2); ctx.lineTo(...top); ctx.stroke();
  ctx.strokeStyle = hi; ctx.lineWidth = 1.6;
  ctx.beginPath();
  ctx.moveTo(b1[0] + (top[0] - b1[0]) * 0.4, b1[1] + (top[1] - b1[1]) * 0.4);
  ctx.lineTo(b2[0] + (top[0] - b2[0]) * 0.7, b2[1] + (top[1] - b2[1]) * 0.7);
  ctx.stroke();
  ctx.strokeStyle = iron; ctx.lineWidth = 3.6;
  ctx.beginPath(); ctx.moveTo(...back); ctx.lineTo(...jib); ctx.stroke();
  ctx.strokeStyle = '#d4a23a'; ctx.lineWidth = 1.3;
  ctx.beginPath(); ctx.moveTo(top[0], top[1] - 5); ctx.lineTo(jib[0], jib[1]); ctx.moveTo(top[0], top[1] - 5); ctx.lineTo(back[0], back[1]); ctx.stroke();
  const sway = active && !reducedMotion ? Math.sin(t * 2.2) * 3.5 : 0;
  const dropLen = Math.max(12, h * 0.45) + (active && !reducedMotion ? Math.sin(t * 1.4) * 5 : 0);
  ctx.strokeStyle = '#383d42'; ctx.lineWidth = 1.4;
  ctx.beginPath(); ctx.moveTo(jib[0], jib[1]); ctx.lineTo(jib[0] + sway, jib[1] + dropLen); ctx.stroke();
  ctx.fillStyle = active ? '#d9a441' : '#9c8663'; ctx.strokeStyle = '#4f3b22'; ctx.lineWidth = 1;
  ctx.fillRect(jib[0] + sway - 4.5, jib[1] + dropLen, 9, 6.5);
  ctx.strokeRect(jib[0] + sway - 4.5, jib[1] + dropLen, 9, 6.5);
  ctx.restore();
}

type WallPalette = ReturnType<typeof wallPalette>;

function drawWallSegment(ctx: CanvasRenderingContext2D, seg: { x: number; y: number; rx: number; ry: number; seedKey: string; }, pal: WallPalette) {
  const { x, y, rx, ry, seedKey } = seg;
  const { wh, ruin, stone, cap } = pal;
  if (ruin < 0.52) {
    box(ctx, { x, y, z: 0, rx, ry, tall: wh, shadow: wh + 3, colour: stone });
    box(ctx, { x, y, z: wh, rx: rx + 0.03, ry: ry + 0.03, tall: 3, colour: cap });
    return;
  }
  const rnd = prng(strSeed(seedKey));
  const horiz = rx >= ry;
  for (let i = 0; i < 3; i++) {
    const u = (i - 1) * 0.64;
    const sx = horiz ? x + rx * u : x;
    const sy = horiz ? y : y + ry * u;
    const srx = horiz ? rx * 0.31 : rx;
    const sry = horiz ? ry : ry * 0.31;
    if (i === 1 && rnd() < ruin * 0.82) {
      box(ctx, { x: sx, y: sy, z: 0, rx: srx * 0.9, ry: sry * 0.9, tall: Math.max(4, Math.round(wh * (0.28 + rnd() * 0.22))), colour: shade(stone, -6) });
      continue;
    }
    const sh = Math.max(7, Math.round(wh * (0.64 + rnd() * 0.34)));
    box(ctx, { x: sx, y: sy, z: 0, rx: srx, ry: sry, tall: sh, colour: stone });
    if (rnd() > 0.45) box(ctx, { x: sx, y: sy, z: sh, rx: srx + 0.02, ry: sry + 0.02, tall: 2.6, colour: cap });
  }
  drawWallCracksAndVines(ctx, { x, y, rx, ry, baseZ: 0, tall: Math.round(wh * 0.8), ruin, seedKey });
}

interface Bastion extends Circle { effH: number; ruined: boolean; seedKey: string }

function drawCylBastion(ctx: CanvasRenderingContext2D, b: Bastion, pal: WallPalette, lodScale: number) {
  const { x, y, r, effH, ruined, seedKey } = b;
  const isArch = pal.style === 'archive';
  const h = isArch ? Math.round(effH * 0.88) : effH;
  const col = isArch ? pal.cap : pal.stone;
  cylinder(ctx, { x, y, z: 0, rx: r + 0.07, ry: r + 0.07, tall: 4, shadow: 4 + h + (ruined ? 0 : 11 + r * 14), colour: pal.plinthCol }, lodScale);
  cylinder(ctx, { x, y, z: 4, rx: r, ry: r, tall: h, colour: col, bandHex: isArch ? '#9e978a' : '#928c80' }, lodScale);
  if (ruined) drawRuinedCylinderTop(ctx, { x, y, rx: r, ry: r, topZ: 4 + h, wallCol: col, seedKey });
  else if (isArch) drawDome(ctx, { x, y, rx: r + 0.05, ry: r + 0.05, baseZ: 4 + h, height: Math.round(10 + r * 12), roofHex: shade(pal.roof, 4), finial: true });
  else drawConicalRoof(ctx, { x, y, rx: r + 0.09, ry: r + 0.09, baseZ: 4 + h, height: Math.round(11 + r * 14), roofHex: shade(pal.roof, 4) });
}

function drawBoxBastion(ctx: CanvasRenderingContext2D, b: Bastion, pal: WallPalette, lodScale: number) {
  const { x, y, r, effH, ruined, seedKey } = b;
  const isFoundry = pal.style === 'foundry';
  const col = isFoundry ? shade(pal.stone, -8) : pal.stone;
  box(ctx, { x, y, z: 0, rx: r + 0.07, ry: r + 0.07, tall: 4, shadow: 4 + effH + (ruined ? 0 : 10 + r * 12), colour: pal.plinthCol });
  box(ctx, { x, y, z: 4, rx: r, ry: r, tall: effH, colour: col });
  if (ruined) {
    drawRuinedTop(ctx, { x, y, rx: r, ry: r, topZ: 4 + effH, wallCol: col, seedKey });
  } else if (isFoundry) {
    drawRoof(ctx, { x, y, rx: r + 0.06, ry: r + 0.06, baseZ: 4 + effH, height: 7, roofHex: shade(pal.roof, -6), style: 'parapet', wallHex: pal.cap }, lodScale);
  } else {
    box(ctx, { x, y, z: 4 + effH, rx: r + 0.05, ry: r + 0.05, tall: 3, colour: pal.cap });
    drawRoof(ctx, { x, y, rx: r + 0.09, ry: r + 0.09, baseZ: 7 + effH, height: Math.round(10 + r * 12), roofHex: shade(pal.roof, 4), style: pal.style === 'atelier' ? 'mansard' : 'pyramid', wallHex: pal.cap }, lodScale);
  }
}

function wallPalette(comp: Compound, wh: number) {
  const eff = comp.pf || comp.f;
  const ruin = comp.ruin || 0;
  const grey = Boolean(eff.stalled);
  const rawRoof = grey ? '#8d8f95' : PALETTES.roofs[comp.appearanceSeed % PALETTES.roofs.length];
  return {
    style: comp.archStyle || 'guildhall', wh, ruin,
    roof: grey ? rawRoof : weatherHex(rawRoof, ruin, '#5e6870', 0.86),
    stone: grey ? '#a5a59e' : weatherHex('#cbc3b1', ruin, '#c0bcb0', 0.86),
    cap: grey ? '#b6b6ae' : weatherHex('#e0d8c6', ruin, '#cec9bc', 0.86),
    plinthCol: grey ? '#8f8f89' : weatherHex('#9a9385', ruin, '#888b85', 0.82),
  };
}

function pushCurtainSegments(ctx: CanvasRenderingContext2D, things: DrawItem[], geom: { cx: number; cy: number; wr: number; wt: number; segHalf: number; segMid: number; factoryName: string; }, pal: WallPalette) {
  const { cx, cy, wr, wt, segHalf, segMid, factoryName } = geom;
  if (segHalf <= 0.15) return;
  for (const sgn of [-1, 1]) {
    const segs = [
      { x: cx + sgn * segMid, y: cy - wr, rx: segHalf, ry: wt, dOff: -0.8, key: `${factoryName}:wn:${sgn}` },
      { x: cx - wr, y: cy + sgn * segMid, rx: wt, ry: segHalf, dOff: -0.8, key: `${factoryName}:ww:${sgn}` },
      { x: cx + sgn * segMid, y: cy + wr, rx: segHalf, ry: wt, dOff: 1.6, key: `${factoryName}:ws:${sgn}` },
      { x: cx + wr, y: cy + sgn * segMid, rx: wt, ry: segHalf, dOff: 1.6, key: `${factoryName}:we:${sgn}` },
    ];
    for (const s of segs) {
      things.push({ d: s.x + s.y + s.dOff, draw: () => drawWallSegment(ctx, { x: s.x, y: s.y, rx: s.rx, ry: s.ry, seedKey: s.key }, pal) });
    }
  }
}

function pushBastion(env: RenderEnv, things: DrawItem[], spec: { x: number; y: number; r: number; h: number; dOff: number; seedKey: string; }, pal: WallPalette) {
  const { x, y, r, h, dOff, seedKey } = spec;
  const ruined = pal.ruin >= 0.55 && (strSeed(seedKey) % 5 !== 0);
  const effH = ruined ? Math.max(10, Math.round(h * (0.68 + (strSeed(seedKey) % 3) * 0.09))) : h;
  const cyl = pal.style === 'citadel' || pal.style === 'guildhall' || pal.style === 'archive';
  things.push({
    d: x + y + dOff,
    draw: () => {
      const b = { x, y, r, effH, ruined, seedKey };
      if (cyl) drawCylBastion(env.ctx, b, pal, env.cam.scale);
      else drawBoxBastion(env.ctx, b, pal, env.cam.scale);
      if (pal.ruin >= 0.45) drawWallCracksAndVines(env.ctx, { x, y, rx: r, ry: r, baseZ: 4, tall: effH, ruin: pal.ruin, seedKey: seedKey + ':v' });
    },
  });
}

function pushCornerAndGateBastions(env: RenderEnv, comp: Compound, geom: { wr: number; wh: number; gate: number; cornerR: number; }, pal: WallPalette, things: DrawItem[]) {
  const { f, cx, cy, maturity } = comp;
  const { wr, wh, gate, cornerR } = geom;
  const bH = wh + (maturity >= 1.35 ? 18 : 11);
  for (const [dx, dy, dOff] of wallCornerOffsets(wr)) {
    pushBastion(env, things, { x: cx + dx, y: cy + dy, r: cornerR, h: bH, dOff, seedKey: `${f.factory}:b:${dx > 0 ? 1 : 0}:${dy > 0 ? 1 : 0}` }, pal);
  }
  if (maturity < 1.35) return;
  for (const sgn of [-1, 1]) {
    pushBastion(env, things, { x: cx + sgn * gate, y: cy + wr, r: 0.36, h: wh + 13, dOff: 1.8, seedKey: `${f.factory}:gs:${sgn}` }, pal);
    pushBastion(env, things, { x: cx + wr, y: cy + sgn * gate, r: 0.36, h: wh + 13, dOff: 1.8, seedKey: `${f.factory}:ge:${sgn}` }, pal);
  }
}

export function pushTownWalls(env: RenderEnv, comp: Compound, things: DrawItem[]) {
  const { f, cx, cy, maturity, snap } = comp;
  if (!snap.founded || f.error) return;
  const wr = townWallR(maturity);
  if (wr <= 0) return;
  const wh = Math.round(14 + Math.min(1.15, maturity - 0.78) * 14);
  const pal = wallPalette(comp, wh);
  const wt = maturity >= 1.35 ? 0.28 : 0.22;
  const gate = Math.min(1.1, wr * 0.25);
  const cornerR = maturity >= 1.35 ? 0.56 : 0.44;
  const segHalf = (wr - cornerR * 0.75 - gate) / 2;
  pushCurtainSegments(env.ctx, things, { cx, cy, wr, wt, segHalf, segMid: gate + segHalf, factoryName: f.factory }, pal);
  pushCornerAndGateBastions(env, comp, { wr, wh, gate, cornerR }, pal, things);
}
