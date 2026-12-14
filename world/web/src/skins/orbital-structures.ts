/** Orbital walls, bastions, 5 HQ roles, 8 district roles, stations, meta towers, and epics. */
import { type TownId } from '../repository-bindings.js';
import { strSeed } from '../math';
import { SC_TOKENS } from './orbital-theme.js';
import type { Position, Station } from '../layout/types.js';
import type { DistrictItem } from '../skin-types.js';
import type { Compound, DrawItem, MetaTower } from '../world-types.js';
import type { SkinGeometry } from '../skin-geometry.js';
import {wallCornerOffsets} from '../math.js';
import {districtRoleFromArch, hqRoleFromStyle} from '../skin-contract.js';
import {isProtossRole, teamAccent} from './orbital-ground.js';

/** Keep luminous roof markings legible at their original radius, with a soft halo outside. */
function drawRoofLight(g: SkinGeometry, spec: Parameters<SkinGeometry['glowEllipse']>[0]) {
  g.softGlow({...spec, rx: spec.rx * 1.6, ry: spec.ry * 1.6, alpha: (spec.alpha ?? 0.25) * 0.45});
  g.glowEllipse(spec);
}

interface Headquarters { cx: number; cy: number; rx: number; ry: number; townId: TownId; maturity: number; ruin: number; tall: number; active: boolean; accent: string }
interface DistrictSurface extends Position { rx: number; ry: number; effH: number; ruin: number; isHot: boolean; hull: string; gold: string; accent: string }
function drawSciFiBastion(g: SkinGeometry, spec: { x: number; y: number; r: number; h: number; accent: string; isProtoss: boolean; ruin: number; }, t: number) {
  const {x, y, r, h, accent, isProtoss, ruin} = spec;
  const hull = ruin >= 0.5 ? '#3c3947' : isProtoss ? '#b8964b' : '#586675';
  if (isProtoss) {
    g.hexPrism({x, y, rx: r, ry: r, h: Math.round(h * 0.75), color: hull, stroke: '#2a2216'});
    if (ruin < 0.55) {
      const bob = g.still.matches ? 0 : Math.sin(t * 3 + x) * 2;
      g.crystal({x, y, z: Math.round(h * 0.78) + bob, r: r * 0.55, h: 13, color: '#4ae0ff', glow: '#38d9f5'});
    } else {
      g.sparkBurst({x, y, z: Math.round(h * 0.7), t, seed: x + y, color: '#b27dff', count: 3});
    }
    return;
  }
  g.slopedBox({x, y, rx: r * 1.06, ry: r * 1.06, topRx: r * 0.78, topRy: r * 0.78, h, color: hull, stroke: '#232b34'});
  g.box({x, y, z: h, rx: r * 0.52, ry: r * 0.52, h: 5, color: ruin >= 0.5 ? '#484252' : '#728294'});
  if (ruin < 0.55) drawRoofLight(g, {x, y, z: h + 6, rx: 4.5, ry: 2.5, color: accent, alpha: 0.75});
  else g.sparkBurst({x, y, z: h + 4, t, seed: x * 3 + y, color: '#f5b638', count: 3});
}

function pushWallSides(g: SkinGeometry, cfg: ReturnType<typeof wallConfig>, things: DrawItem[]) {
  const {cx, cy, wr, segHalf, segMid, wt, wh, hull, accent, isProtoss, ruin} = cfg;
  const wallSeg = (wx: number, wy: number, rx: number, ry: number) => {
    const h = ruin >= 0.55 ? Math.round(wh * 0.55) : wh;
    g.box({x: wx, y: wy, rx, ry, h, color: hull, stroke: '#1c232d'});
    if (ruin < 0.5) g.box({x: wx, y: wy, z: h, rx: rx * 0.92, ry: ry * 0.92, h: 2.5, color: isProtoss ? '#4ae0ff' : accent});
  };
  for (const sgn of [-1, 1]) {
    things.push({d: cx + sgn * segMid + cy - wr - 0.8, draw: () => wallSeg(cx + sgn * segMid, cy - wr, segHalf, wt)});
    things.push({d: cx - wr + cy + sgn * segMid - 0.8, draw: () => wallSeg(cx - wr, cy + sgn * segMid, wt, segHalf)});
    things.push({d: cx + sgn * segMid + cy + wr + 1.6, draw: () => wallSeg(cx + sgn * segMid, cy + wr, segHalf, wt)});
    things.push({d: cx + wr + cy + sgn * segMid + 1.6, draw: () => wallSeg(cx + wr, cy + sgn * segMid, wt, segHalf)});
  }
}

function wallConfig(g: SkinGeometry, comp: Compound, wr: number) {
  const {cx, cy, maturity, f, pf} = comp;
  const ruin = comp.ruin || 0;
  const isProtoss = isProtossRole(hqRoleFromStyle(comp.archStyle));
  const wh = Math.round(11 + Math.min(1.15, maturity - 0.78) * 12);
  const cornerR = maturity >= 1.35 ? 0.52 : 0.42;
  const gate = Math.min(1.1, wr * 0.25);
  const segHalf = (wr - cornerR * 0.75 - gate) / 2;
  return {
    cx, cy, wr, segHalf, segMid: gate + segHalf, cornerR, wh, ruin, isProtoss,
    wt: maturity >= 1.35 ? 0.26 : 0.2,
    bH: wh + (maturity >= 1.35 ? 14 : 9),
    accent: teamAccent(g, comp.appearanceSeed, ruin, (pf || f).stalled),
    hull: ruin >= 0.5 ? '#3d3948' : isProtoss ? '#9c8248' : '#4f5d6c',
  };
}

export function pushTownWalls(g: SkinGeometry, comp: Compound, things: DrawItem[], t: number) {
  if (!comp.snap.founded || comp.f.error) return;
  const wr = g.townWallR(comp.maturity);
  if (wr <= 0) return;
  const cfg = wallConfig(g, comp, wr);
  if (cfg.segHalf > 0.15) pushWallSides(g, cfg, things);
  for (const [dx, dy, dOff] of wallCornerOffsets(wr)) {
    const spec = {x: cfg.cx + dx, y: cfg.cy + dy, r: cfg.cornerR, h: cfg.bH, accent: cfg.accent, isProtoss: cfg.isProtoss, ruin: cfg.ruin};
    things.push({d: cfg.cx + dx + cfg.cy + dy + dOff, draw: () => drawSciFiBastion(g, spec, t)});
  }
}

function drawRadarDish(g: SkinGeometry, spec: { x: number; y: number; z: number; angle: number; active: boolean; accent: string; }) {
  const {x, y, z, angle, active, accent} = spec;
  const {ctx, P} = g;
  const [px, py] = P(x, y, z);
  const dx = Math.cos(angle) * 7, dy = Math.sin(angle) * 3.5;
  ctx.save();
  ctx.strokeStyle = '#9db4c8';
  ctx.lineWidth = 2;
  ctx.beginPath();
  ctx.moveTo(px, py + 5);
  ctx.lineTo(px, py);
  ctx.stroke();
  ctx.fillStyle = '#4c5c6e';
  ctx.strokeStyle = active ? '#4ae0ff' : accent;
  ctx.lineWidth = 1.4;
  ctx.beginPath();
  ctx.ellipse(px + dx * 0.4, py - 2 + dy * 0.4, 7.5, 4.2, Math.sin(angle) * 0.35, 0, Math.PI * 2);
  ctx.fill();
  ctx.stroke();
  ctx.restore();
}

function drawTerranStarport(g: SkinGeometry, hq: Headquarters, t: number) {
  const {cx, cy, rx, ry, tall, accent, ruin, active, townId} = hq;
  const hull = ruin >= 0.5 ? '#3a3746' : '#586778';
  g.hexPrism({x: cx, y: cy, rx: rx * 1.12, ry: ry * 1.12, h: 7, color: '#343f4c', stroke: '#1c232d'});
  g.slopedBox({x: cx, y: cy, z: 7, rx: rx * 1.02, ry: ry * 1.02, topRx: rx * 0.86, topRy: ry * 0.86, h: tall, color: hull, stroke: '#232c38'});
  g.hazardBand({a: [cx - rx * 0.9, cy + ry * 0.95], b: [cx + rx * 0.9, cy + ry * 0.95], z0: 7, z1: 11, stripes: 6});
  g.box({x: cx, y: cy, z: 7 + tall, rx: rx * 0.72, ry: ry * 0.72, h: 4, color: '#2a3442', stroke: '#4ae0ff'});
  g.box({x: cx - rx * 0.55, y: cy - ry * 0.45, z: 7 + tall, rx: 0.2, ry: 0.2, h: 16, color: '#485666', stroke: '#1c232d'});
  g.box({x: cx + rx * 0.55, y: cy - ry * 0.45, z: 7 + tall, rx: 0.2, ry: 0.2, h: 16, color: '#485666', stroke: '#1c232d'});
  if (ruin < 0.5) {
    drawRoofLight(g, {x: cx, y: cy, z: 12 + tall, rx: rx * 28, ry: ry * 14, color: active ? '#38d9f5' : accent, alpha: active ? 0.34 : 0.2});
    const angle = g.still.matches ? 0.5 : t * (active ? 2.4 : 0.7);
    drawRadarDish(g, {x: cx + rx * 0.35, y: cy + ry * 0.2, z: 13 + tall, angle, active, accent});
    if (active) g.sparkBurst({x: cx - rx * 0.55, y: cy - ry * 0.45, z: 24 + tall, t, seed: strSeed(townId), color: '#62e6ff', count: 4});
  } else {
    g.sparkBurst({x: cx, y: cy, z: 12 + tall, t, seed: strSeed(townId), color: '#b27dff', count: 3});
  }
  return 28 + tall;
}

function drawTerranCommandCenter(g: SkinGeometry, hq: Headquarters, t: number) {
  const {cx, cy, rx, ry, tall, accent, ruin, active, townId} = hq;
  const hull = ruin >= 0.5 ? '#3e3a4a' : '#637385';
  const trim = ruin >= 0.5 ? '#2b2834' : '#3a4654';
  g.box({x: cx, y: cy, rx: rx * 1.12, ry: ry * 1.12, h: 6, color: trim, stroke: '#1c222b'});
  g.slopedBox({x: cx, y: cy, z: 6, rx: rx * 1.04, ry: ry * 1.04, topRx: rx * 0.78, topRy: ry * 0.78, h: tall, color: hull, stroke: '#232c38'});
  for (const [sx, sy] of [[-1, 1], [1, 1], [1, -1]]) {
    g.box({x: cx + sx * rx * 0.78, y: cy + sy * ry * 0.78, z: 6, rx: 0.26, ry: 0.26, h: Math.round(tall * 0.65), color: trim});
  }
  g.slopedBox({x: cx, y: cy, z: 6 + tall, rx: rx * 0.56, ry: ry * 0.56, topRx: rx * 0.38, topRy: ry * 0.38, h: 12, color: '#7d8fa2', stroke: '#26313e'});
  g.box({x: cx, y: cy, z: 18 + tall, rx: rx * 0.34, ry: ry * 0.34, h: 4, color: accent});
  if (ruin < 0.5) {
    drawRoofLight(g, {x: cx, y: cy, z: 22 + tall, rx: 8, ry: 4, color: active ? '#4ae0ff' : accent, alpha: 0.65});
    drawRadarDish(g, {x: cx - rx * 0.3, y: cy - ry * 0.2, z: 20 + tall, angle: g.still.matches ? 0.7 : t * 1.1 + strSeed(townId), active, accent});
  } else {
    g.sparkBurst({x: cx, y: cy, z: 18 + tall, t, seed: strSeed(townId), color: '#f5b638', count: 3});
  }
  return 28 + tall;
}

function drawProtossNexus(g: SkinGeometry, hq: Headquarters, t: number) {
  const {cx, cy, rx, ry, tall, ruin, active, townId, maturity} = hq;
  const gold = ruin >= 0.5 ? '#4c4352' : '#c7a454';
  const darkGold = ruin >= 0.5 ? '#352e3b' : '#856c35';
  const h1 = Math.round(tall * 0.68), h2 = Math.round(tall * 0.38);
  g.hexPrism({x: cx, y: cy, rx: rx * 1.15, ry: ry * 1.15, h: 6, color: darkGold, stroke: '#2c2214'});
  g.slopedBox({x: cx, y: cy, z: 6, rx: rx * 1.02, ry: ry * 1.02, topRx: rx * 0.72, topRy: ry * 0.72, h: h1, color: gold, stroke: '#3a2d18'});
  g.slopedBox({x: cx, y: cy, z: 6 + h1, rx: rx * 0.68, ry: ry * 0.68, topRx: rx * 0.42, topRy: ry * 0.42, h: h2, color: '#d9ba6a', stroke: '#4a3a1e'});
  const crownZ = 8 + h1 + h2;
  if (ruin < 0.52) {
    const bob = g.still.matches ? 0 : Math.sin(t * 2.6 + strSeed(townId)) * 3;
    drawRoofLight(g, {x: cx, y: cy, z: crownZ, rx: rx * 26, ry: ry * 13, color: '#38d9f5', alpha: active ? 0.42 : 0.24});
    g.crystal({x: cx, y: cy, z: crownZ + 4 + bob, r: Math.max(0.24, rx * 0.32), h: 20 + maturity * 10, color: '#5ef0ff', glow: '#38d9f5'});
    return crownZ + 28 + Math.round(maturity * 10);
  }
  g.sparkBurst({x: cx, y: cy, z: crownZ, t, seed: strSeed(townId), color: '#b27dff', count: 3});
  return crownZ + 12;
}

function drawXelNagaTemple(g: SkinGeometry, hq: Headquarters, t: number) {
  const {cx, cy, rx, ry, tall, ruin, active, townId, maturity} = hq;
  const stone = ruin >= 0.5 ? '#393242' : '#424b57';
  const trim = ruin >= 0.5 ? '#584b68' : '#b59a58';
  const h1 = Math.round(tall * 0.72), h2 = Math.round(tall * 0.36);
  g.hexPrism({x: cx, y: cy, rx: rx * 1.16, ry: ry * 1.16, h: 7, color: stone, stroke: '#1c232d'});
  g.slopedBox({x: cx, y: cy, z: 7, rx, ry, topRx: rx * 0.78, topRy: ry * 0.78, h: h1, color: stone, stroke: trim});
  g.hexPrism({x: cx, y: cy, z: 7 + h1, rx: rx * 0.62, ry: ry * 0.62, h: h2, color: trim, stroke: '#28231a'});
  const orbZ = 14 + h1 + h2;
  if (ruin < 0.52) {
    const bob = g.still.matches ? 0 : Math.sin(t * 2.2 + strSeed(townId)) * 2.5;
    g.energyRing({x: cx, y: cy, z: orbZ - 2, rx: rx * 20, ry: ry * 10, color: 'rgba(64,240,192,.62)', lw: 1.5});
    g.softGlow({x: cx, y: cy, z: orbZ + bob, rx: 14, ry: 14, color: '#38f0c0', alpha: active ? 0.38 : 0.24});
    const [px, py] = g.P(cx, cy, orbZ + bob);
    g.ctx.fillStyle = '#7affde';
    g.ctx.beginPath();
    g.ctx.arc(px, py, 6.5 + maturity * 2, 0, Math.PI * 2);
    g.ctx.fill();
  }
  return orbZ + 18;
}

function drawTerranEngBay(g: SkinGeometry, hq: Headquarters, t: number) {
  const {cx, cy, rx, ry, tall, accent, ruin, active} = hq;
  const hull = ruin >= 0.5 ? '#3c3947' : '#68788a';
  g.hexPrism({x: cx, y: cy, rx: rx * 1.05, ry: ry * 1.05, h: 5, color: '#343f4c', stroke: '#1c232d'});
  g.slopedBox({x: cx, y: cy, z: 5, rx: rx * 0.92, ry: ry * 0.92, topRx: rx * 0.62, topRy: ry * 0.62, h: tall, color: hull, stroke: '#232c38'});
  if (ruin < 0.52) {
    drawRoofLight(g, {x: cx, y: cy, z: 6 + tall, rx: rx * 18, ry: ry * 9, color: active ? '#4ae0ff' : accent, alpha: 0.45});
    drawRadarDish(g, {x: cx, y: cy, z: 8 + tall, angle: g.still.matches ? 0.4 : t * 1.6, active, accent});
  }
  return 18 + tall;
}

const HQ_DRAWERS = Object.freeze<Record<string, typeof drawTerranStarport>>({
  autonomous: drawTerranStarport,
  systems: drawTerranCommandCenter,
  web: drawProtossNexus,
  docs: drawXelNagaTemple,
  script: drawTerranEngBay,
});

function drawOrbitalFactoryCollar(g: SkinGeometry, hq: Headquarters, t: number) {
  const { cx, cy, rx, ry, active, townId } = hq;
  const col = active ? '#f5b638' : 'rgba(245,182,56,.52)';
  g.energyRing({ x: cx, y: cy, z: 2, rx: rx * 42, ry: ry * 21, color: col, lw: active ? 1.6 : 1.1, dash: [6, 4] });
  if (active && !g.still.matches) {
    g.sparkBurst({ x: cx + rx * 0.55, y: cy - ry * 0.45, z: 24 + hq.tall, t, seed: strSeed(townId) + 7, color: '#f5b638', count: 4 });
  }
}

export function drawTownCenter(g: SkinGeometry, comp: Compound, t: number) {
  const {f, pf, cx, cy, maturity, snap} = comp;
  const eff = pf || f;
  if (!snap.founded) {
    g.wireBox({x: cx, y: cy, rx: 0.5, ry: 0.5, h: 14, stroke: 'rgba(56,217,245,.65)', fill: 'rgba(56,217,245,.12)'});
    comp.peakZ = 18;
    return;
  }
  const ruin = comp.ruin || 0;
  const role = hqRoleFromStyle(comp.archStyle);
  const hq = {
    cx, cy, maturity, ruin, townId: comp.townId,
    rx: g.townRx(maturity), ry: g.townRy(maturity),
    tall: Math.round(18 + maturity * 26),
    active: !!eff.active,
    accent: teamAccent(g, comp.appearanceSeed, ruin, eff.stalled),
  };
  comp.peakZ = g.withGroundShadow({x: cx, y: cy, rx: hq.rx, ry: hq.ry, height: 40 + hq.tall}, () => (HQ_DRAWERS[role] || drawTerranEngBay)(g, hq, t));
  if (!g.isRepo(f) && ruin < 0.6) drawOrbitalFactoryCollar(g, hq, t);
}

const DISTRICT_DRAWERS = Object.freeze<Record<string, (g: SkinGeometry, ctx: DistrictSurface, t: number) => void>>({
  ui(g: SkinGeometry, ctx: DistrictSurface) {
    const {x, y, rx, ry, effH, gold, ruin, isHot} = ctx;
    g.slopedBox({x, y, rx, ry, topRx: rx * 0.76, topRy: ry * 0.76, h: effH, color: gold, stroke: '#3a2d18'});
    if (ruin < 0.55) drawRoofLight(g, {x, y, z: effH + 2, rx: rx * 18, ry: ry * 9, color: '#38d9f5', alpha: isHot ? 0.52 : 0.28});
  },
  docs(g: SkinGeometry, ctx: DistrictSurface) {
    const {x, y, rx, ry, effH, gold, ruin} = ctx;
    g.hexPrism({x, y, rx: rx * 0.9, ry: ry * 0.9, h: Math.round(effH * 0.55), color: gold, stroke: '#3a2d18'});
    if (ruin < 0.55) g.crystal({x, y, z: Math.round(effH * 0.6), r: rx * 0.5, h: Math.round(effH * 0.85), color: '#4ae0ff', glow: '#38d9f5'});
  },
  tests(g: SkinGeometry, ctx: DistrictSurface, t: number) {
    const {x, y, rx, ry, effH, ruin, isHot, accent} = ctx;
    g.hexPrism({x, y, rx: rx * 0.88, ry: ry * 0.88, h: effH, color: '#485666', stroke: '#1c232d'});
    g.box({x, y, z: effH, rx: rx * 0.45, ry: ry * 0.45, h: 6, color: ruin >= 0.5 ? '#4c4358' : '#7b8fa4'});
    if (ruin < 0.55) drawRadarDish(g, {x, y, z: effH + 7, angle: g.still.matches ? 0.3 : t * 2 + x, active: isHot, accent});
  },
  data(g: SkinGeometry, ctx: DistrictSurface) {
    const {x, y, rx, ry, effH, ruin} = ctx;
    const h = Math.round(effH * 0.85);
    g.hexPrism({x, y, rx: rx * 0.96, ry: ry * 0.96, h, color: '#3c4956', stroke: '#1c232d'});
    if (ruin < 0.55) drawRoofLight(g, {x, y, z: h + 1, rx: rx * 18, ry: ry * 9, color: '#38e88a', alpha: 0.48});
  },
  protocol(g: SkinGeometry, ctx: DistrictSurface) {
    const {x, y, rx, ry, effH, ruin} = ctx;
    const h = Math.round(effH * 1.15);
    g.hexPrism({x, y, rx: rx * 0.68, ry: ry * 0.68, h, color: '#526275', stroke: '#1c232d'});
    if (ruin < 0.55) drawRoofLight(g, {x, y, z: h + 3, rx: 9, ry: 4.5, color: '#b27dff', alpha: 0.55});
  },
});

function drawTerranDistrict(g: SkinGeometry, ctx: DistrictSurface) {
  const {x, y, rx, ry, effH, hull, ruin, accent} = ctx;
  g.slopedBox({x, y, rx, ry, topRx: rx * 0.8, topRy: ry * 0.8, h: effH, color: hull, stroke: '#232c38'});
  g.box({x, y, z: effH, rx: rx * 0.55, ry: ry * 0.55, h: 3.5, color: ruin >= 0.5 ? '#484152' : accent});
}

export function drawDistrictStructure(g: SkinGeometry, item: DistrictItem, t = 0) {
  const {sub, d, townId, isHot, ruin = 0} = item;
  const role = districtRoleFromArch(sub.arch);
  const effH = Math.max(8, Math.round(sub.tall * (ruin >= 0.6 ? 0.72 : 1)));
  const accent = isHot ? '#4ae0ff' : SC_TOKENS.districtRoofs[Math.abs(strSeed(townId) + d.idx) % SC_TOKENS.districtRoofs.length];
  const ctx = {
    x: sub.x, y: sub.y, rx: sub.rx, ry: sub.ry, effH, ruin, isHot, accent,
    hull: ruin >= 0.5 ? '#3e394a' : '#586878',
    gold: ruin >= 0.5 ? '#4e4556' : '#c29f52',
  };
  g.withGroundShadow({...sub, height: effH * 1.45 + 6}, () => (DISTRICT_DRAWERS[role] || drawTerranDistrict)(g, ctx, t));
  if (ruin >= 0.55 && sub.isMain) g.sparkBurst({x: sub.x, y: sub.y, z: effH + 2, t, seed: sub.x + sub.y, color: '#b27dff', count: 2});
}

export function drawStation(g: SkinGeometry, station: Station, townId: TownId, t: number) {
  const {x, y, group} = station;
  const active = group && group.state === 'running';
  const failed = group && group.state === 'failed';
  const col = failed ? '#f25c54' : active ? '#38d9f5' : '#64798e';
  g.hexPrism({x, y, rx: 0.5, ry: 0.5, h: 5, shadow: 24, color: '#303b48', stroke: '#1c232d'});
  g.slopedBox({x, y, z: 5, rx: 0.42, ry: 0.42, topRx: 0.28, topRy: 0.28, h: 12, color: '#5a6b7d', stroke: '#232c38'});
  drawRoofLight(g, {x, y, z: 18, rx: 9, ry: 4.5, color: col, alpha: active ? 0.65 : 0.35});
  if (active) drawRadarDish(g, {x, y, z: 18, angle: g.still.matches ? 0.5 : t * 2.5 + strSeed(townId), active: true, accent: col});
}

export function drawMetaTower(g: SkinGeometry, meta: MetaTower, t: number) {
  const {x, y, f} = meta;
  const col = f.stalled ? '#f25c54' : '#b782ff';
  g.hexPrism({x, y, rx: 0.68, ry: 0.68, h: 8, shadow: 62, color: '#36324a', stroke: '#1c1828'});
  g.hexPrism({x, y, z: 8, rx: 0.44, ry: 0.44, h: 34, color: '#504770', stroke: '#241f36'});
  const bob = g.still.matches ? 0 : Math.sin(t * 2.8) * 3;
  g.crystal({x, y, z: 44 + bob, r: 0.28, h: 18, color: col, glow: col});
  g.energyRing({x, y, z: 42, rx: 20, ry: 10, color: 'rgba(183,130,255,.72)', lw: 1.6});
  g.softGlow({x, y, rx: 28, ry: 14, color: col, alpha: 0.22});
  if (f.active) g.beam({x1: x, y1: y, z1: 64, x2: x, y2: y, z2: 110, color: col, lw: 2.2, alpha: 0.55});
}

export function drawEpicMonument(g: SkinGeometry, ep: Compound['epics'][number], townId: TownId, t: number) {
  const bob = g.still.matches ? 0 : Math.sin(t * 2.4 + strSeed(townId)) * 2;
  g.hexPrism({x: ep.x, y: ep.y, rx: 0.38, ry: 0.38, h: 8, shadow: 28, color: '#8c7238', stroke: '#2a2214'});
  g.crystal({x: ep.x, y: ep.y, z: 10 + bob, r: 0.2, h: 18, color: '#5ef0ff', glow: '#38d9f5'});
}
