import { SC_TOKENS } from './orbital-theme.js';
import { paintOrbitalTerrain } from './orbital-terrain.js';
import { drawStarcraftClearing } from '../clearing-render.js';
import { compoundLocalRoads } from '../road-focus.js';
import { fillJunctionFillets, strokeCachedPath, strokeMapBand, walkRoadSamples, withFlattenedRoad, withIsoGround } from '../road-surface';
import type { Factory } from '../factory-types.js';
import type { Position, Ruins } from '../layout/types.js';
import type { RoadFocus, RoadHighlight, RoadLayer } from '../skin-types.js';
import type { Compound, RepoRoad, TerrainPass, World } from '../world-types.js';
import { buildSkinIsoKit, type SkinGeometry } from '../skin-geometry.js';
import { scenerySprites } from '../scenery-sprites';
/** Orbital theme canyon terrain, roads, pads, and biome props. */
import {hqRoleFromStyle} from '../skin-contract.js';

const TEAM_COLORS = SC_TOKENS.roofs;

export function isProtossRole(role: string) {
  return role === 'web' || role === 'docs';
}

export function teamAccent(g: SkinGeometry, slot: number, ruin: number, stalled: Factory["stalled"]) {
  if (stalled) return '#7c8999';
  return g.weatherHex(TEAM_COLORS[slot % TEAM_COLORS.length], ruin, '#645478', 0.85);
}

export function drawTerrain(g: SkinGeometry, cache: TerrainPass) {
  paintOrbitalTerrain(cache.tctx, g.cam, cache.tc.width, cache.tc.height);
}

function drawPlateSeams(ctx: CanvasRenderingContext2D, pts: number[][], halfW: number, spacing: number) {
  strokeCachedPath(ctx, pts, `sc-seams:${halfW}:${spacing}`, { width: 0.036, color: 'rgba(14,20,28,.62)', cap: 'butt' }, path => {
    walkRoadSamples(pts, spacing, s => {
      path.moveTo(s.x - s.nx * halfW, s.y - s.ny * halfW);
      path.lineTo(s.x + s.nx * halfW, s.y + s.ny * halfW);
    }, spacing * 0.5);
  });
}

function drawOrganicRoadBorder(g: SkinGeometry, item: RoadLayer) {
  const { grade = 0, ruin = 0 } = item;
  if (ruin >= 0.48) return;
  const baseW = grade >= 2 ? 0.56 : grade === 1 ? 0.44 : 0.30;
  withFlattenedRoad(g.ctx, item.pts, pts => {
    strokeMapBand(g.ctx, pts, { width: baseW + 0.08, color: 'rgba(16,22,30,.86)' });
  });
}

function drawOrganicRoadDeck(g: SkinGeometry, item: RoadLayer) {
  const { grade = 0, ruin = 0 } = item;
  const { ctx } = g;
  withFlattenedRoad(ctx, item.pts, pts => {
    if (ruin >= 0.48) {
      const w = grade >= 2 ? 0.50 : 0.34;
      strokeMapBand(ctx, pts, { width: w, color: 'rgba(84,64,104,.58)', cap: 'butt', dash: [0.42, 0.36] });
      return;
    }
    const baseW = grade >= 2 ? 0.56 : grade === 1 ? 0.44 : 0.30;
    strokeMapBand(ctx, pts, { width: baseW, color: grade >= 2 ? '#364556' : '#2c3846' });
    drawPlateSeams(ctx, pts, baseW * 0.48, 0.52);
    strokeMapBand(ctx, pts, {
      width: 0.06,
      color: grade >= 2 ? 'rgba(56,217,245,.58)' : 'rgba(240,180,41,.40)',
      cap: 'butt',
      dash: [0.22, 0.34],
    });
  });
}

export function drawOrganicRoad(g: SkinGeometry, item: RoadLayer) {
  drawOrganicRoadBorder(g, item);
  drawOrganicRoadDeck(g, item);
}

function regionalRoadColor(road: RepoRoad) {
  if ((road.ruin || 0) >= 0.5) return '#8d6eb0';
  if (road.kind === 'submodule') return '#38d9f5';
  return road.grade >= 2 ? '#f5b638' : '#7cb8d4';
}

function regionalRoadDash(road: RepoRoad) {
  if ((road.ruin || 0) >= 0.5) return [0.42, 0.42];
  return road.kind !== 'submodule' && road.grade < 2 ? [0.55, 0.32] : undefined;
}

export function drawRegionalRoad(g: SkinGeometry, road: RepoRoad, state: RoadHighlight) {
  const raw = road.renderPts && road.renderPts.length >= 2 ? road.renderPts : road.pts;
  const {ctx} = g;
  const isSub = road.kind === 'submodule';
  const ruined = (road.ruin || 0) >= 0.5;
  withFlattenedRoad(ctx, raw, pts => {
    if (state.dimmed) ctx.globalAlpha = 0.28;
    const accent = regionalRoadColor(road);
    if (state.highlight) strokeMapBand(ctx, pts, { width: 1.44, color: isSub ? 'rgba(56,217,245,.26)' : 'rgba(245,182,56,.26)' });
    strokeMapBand(ctx, pts, { width: 1.24, color: 'rgba(18,12,8,.42)' });
    strokeMapBand(ctx, pts, { width: 1.10, color: '#17202b' });
    strokeMapBand(ctx, pts, { width: 0.98, color: ruined ? '#2b2535' : '#2e3b4a' });
    drawPlateSeams(ctx, pts, 0.48, 0.68);
    strokeMapBand(ctx, pts, { width: 0.05, color: 'rgba(136,174,210,.26)', offset: -0.46 });
    strokeMapBand(ctx, pts, { width: 0.14, color: 'rgba(16,24,34,.46)', offsets: [-0.35, 0.35] });
    strokeMapBand(ctx, pts, {
      width: state.highlight ? 0.11 : isSub ? 0.095 : 0.075,
      color: accent,
      cap: 'butt',
      dash: regionalRoadDash(road),
    });
  });
}

interface BasePad { center: number[]; cx: number; cy: number; padR: number; role: string; ruin: number }

function drawProtossPad(g: SkinGeometry, { cx, cy, padR, role, ruin, center }: BasePad) {
  const { ctx } = g;
  const fieldCol = ruin >= 0.5 ? '#5e3c78' : role === 'docs' ? '#36e0b8' : '#38d9f5';
  g.softGlow({x: cx, y: cy, rx: padR * 1.12, ry: padR * 0.56, color: '#0d131a', alpha: 0.36});
  g.softGlow({x: cx, y: cy, rx: padR * 1.06, ry: padR * 0.53, color: fieldCol, alpha: ruin >= 0.5 ? 0.14 : 0.18});
  const ringCol = ruin >= 0.5 ? 'rgba(130,90,165,.42)' : 'rgba(56,217,245,.52)';
  g.energyRing({x: cx, y: cy, rx: padR, ry: padR * 0.5, color: ringCol, lw: 1.6, dash: [6, 5]});
  ctx.fillStyle = ruin >= 0.5 ? '#2c2536' : '#262d3a';
  ctx.beginPath();
  ctx.ellipse(center[0], center[1], padR * 0.72, padR * 0.36, 0, 0, Math.PI * 2);
  ctx.fill();
  g.energyRing({x: cx, y: cy, rx: padR * 0.56, ry: padR * 0.28, color: ruin >= 0.5 ? 'rgba(154,104,196,.26)' : 'rgba(116,232,255,.28)', lw: 1.0});
}

function drawTerranPad(g: SkinGeometry, { cx, cy, padR, role, ruin, center }: BasePad) {
  const { ctx } = g;
  g.softGlow({x: cx, y: cy, rx: padR * 1.10, ry: padR * 0.55, color: '#100c0a', alpha: 0.40});
  ctx.fillStyle = ruin >= 0.5 ? '#2c2732' : '#323a46';
  ctx.beginPath();
  ctx.ellipse(center[0], center[1], padR, padR * 0.5, 0, 0, Math.PI * 2);
  ctx.fill();
  // Armored deck-plate expansion seams + ENE sunlit metallic rim highlight.
  ctx.save();
  ctx.strokeStyle = 'rgba(14,20,28,.44)';
  ctx.lineWidth = 1.0;
  ctx.beginPath();
  ctx.moveTo(center[0] - padR * 0.88, center[1]); ctx.lineTo(center[0] + padR * 0.88, center[1]);
  ctx.moveTo(center[0], center[1] - padR * 0.44); ctx.lineTo(center[0], center[1] + padR * 0.44);
  ctx.stroke();
  ctx.strokeStyle = role === 'autonomous' ? 'rgba(245,182,56,.62)' : 'rgba(104,132,160,.52)';
  ctx.lineWidth = 2;
  ctx.beginPath();
  ctx.ellipse(center[0], center[1], padR, padR * 0.5, 0, 0, Math.PI * 2);
  ctx.stroke();
  ctx.strokeStyle = 'rgba(186,214,238,.28)';
  ctx.lineWidth = 1.1;
  ctx.beginPath();
  ctx.ellipse(center[0], center[1], padR * 0.98, padR * 0.49, 0, -Math.PI * 0.85, Math.PI * 0.1);
  ctx.stroke();
  ctx.restore();
  g.energyRing({x: cx, y: cy, rx: padR * 0.82, ry: padR * 0.41, color: 'rgba(56,217,245,.28)', lw: 1.2, dash: [8, 6]});
}

function computeBasePadR(g: SkinGeometry, maturity: number, role: string) {
  const rx = g.townRx(maturity);
  if (role === 'autonomous' || maturity >= 0.42) {
    const extra = (role === 'autonomous' ? 1.1 : 0.95) + Math.min(0.6, Math.max(0, maturity - 0.42) * 0.5);
    return 64 * (rx + extra);
  }
  return 48 * (rx + 0.38);
}

function drawBaseJunctions(g: SkinGeometry, comp: Compound, pass: 'edge' | 'fill') {
  if (!comp.junctions?.length || (comp.ruin || 0) >= 0.48) return;
  const { ctx } = g;
  withIsoGround(ctx, () => {
    for (const j of comp.junctions!) {
      if (j.onStone) continue;
      const reach = j.hostW >= 0.45 ? 0.30 : 0.22;
      if (pass === 'edge') {
        ctx.fillStyle = 'rgba(16,22,30,.86)';
        fillJunctionFillets(ctx, j, j.hostW + 0.04, j.branchW + 0.04, reach);
      } else {
        ctx.fillStyle = j.grade >= 2 ? '#364556' : '#2c3846';
        fillJunctionFillets(ctx, j, j.hostW, j.branchW, reach);
      }
    }
  });
}

function drawBaseRoads(g: SkinGeometry, comp: Compound) {
  const layers = compoundLocalRoads(comp);
  for (const item of layers) drawOrganicRoadBorder(g, item);
  drawBaseJunctions(g, comp, 'edge');
  for (const item of layers) drawOrganicRoadDeck(g, item);
  drawBaseJunctions(g, comp, 'fill');
}

function drawBaseDistrictPads(g: SkinGeometry, comp: Compound, role: string) {
  const protoss = isProtossRole(role);
  const padColor = protoss ? '#25394c' : '#2b3440';
  const rimColor = protoss ? 'rgba(56,217,245,.26)' : 'rgba(128,154,180,.26)';
  for (const d of comp.districts) {
    if (d.locAtT < 3500 && d.roadGrade === 0) continue;
    const yr = 12 + d.radius * 24;
    g.softGlow({x: d.x, y: d.y, rx: yr * 1.12, ry: yr * 0.56, color: '#0c1016', alpha: 0.34});
    g.glowEllipse({x: d.x, y: d.y, rx: yr, ry: yr * 0.5, color: padColor, alpha: 0.90});
    g.energyRing({x: d.x, y: d.y, rx: yr, ry: yr * 0.5, color: rimColor, lw: 1.0});
  }
  for (const s of comp.sites) {
    g.softGlow({x: s.x, y: s.y, rx: 34, ry: 17, color: '#38d9f5', alpha: 0.24});
    g.energyRing({x: s.x, y: s.y, rx: 34, ry: 17, color: 'rgba(56,217,245,.72)', lw: 1.4, dash: [5, 4]});
  }
}

function drawBaseWallApron(g: SkinGeometry, comp: Compound, ruin: number) {
  const wr = g.townWallR(comp.maturity);
  if (wr <= 0 || comp.f.error) return;
  const pad = wr + 0.32;
  const {cx, cy} = comp;
  const pts = [g.P(cx - pad, cy - pad), g.P(cx + pad, cy - pad), g.P(cx + pad, cy + pad), g.P(cx - pad, cy + pad)];
  g.poly(pts, ruin >= 0.5 ? 'rgba(42,32,52,.78)' : 'rgba(34,43,56,.82)',
    ruin >= 0.5 ? 'rgba(148,92,188,.5)' : 'rgba(84,186,232,.46)', 1.8);
}

function drawBasePad(g: SkinGeometry, comp: Compound) {
  const {cx, cy, maturity, snap} = comp;
  const ruin = comp.ruin || 0;
  const role = hqRoleFromStyle(comp.archStyle);
  if (!snap.founded) {
    g.energyRing({x: cx, y: cy, rx: 34, ry: 17, color: 'rgba(56,217,245,.38)', lw: 1.2, dash: [4, 4]});
    return;
  }
  const padR = computeBasePadR(g, maturity, role);
  if (ruin >= 0.35) {
    g.softGlow({x: cx, y: cy, rx: padR * 1.22, ry: padR * 0.61, color: '#5d2d73', alpha: 0.22 + ruin * 0.26});
    g.energyRing({x: cx, y: cy, rx: padR * 1.12, ry: padR * 0.56, color: 'rgba(154,84,196,.42)', lw: 1.4, dash: [8, 6]});
  }
  const { P } = g;
  const padSpec = {cx, cy, padR, role, ruin, center: P(cx, cy)};
  if (isProtossRole(role)) drawProtossPad(g, padSpec);
  else drawTerranPad(g, padSpec);
  drawBaseWallApron(g, comp, ruin);
  drawBaseDistrictPads(g, comp, role);
}

export function drawGroundLayers(g: SkinGeometry, world: World | null, focus: RoadFocus) {
  g.renderWorldGround(world, focus, {
    clearing: comp => drawStarcraftClearing(g.ctx, comp),
    compoundRoads: comp => { if (comp.snap.founded) drawBaseRoads(g, comp); },
    regionalRoad: (road, state) => drawRegionalRoad(g, road, state),
    compound: comp => drawBasePad(g, comp),
    organicRoad: item => drawOrganicRoad(g, item),
  });
}

function drawVespeneGeyser(g: SkinGeometry, x: number, y: number, h: number, t: number) {
  g.slopedBox({x, y, rx: 0.34, ry: 0.3, topRx: 0.18, topRy: 0.16, h: 6, color: '#3d332f'});
  g.softGlow({x, y, z: 6, rx: 9, ry: 4.5, color: '#3ef08a', alpha: 0.55});
  const [px, py] = g.P(x, y, 7);
  const {ctx} = g;
  ctx.save();
  for (let i = 0; i < 3; i++) {
    const phase = (t * 0.7 + i * 0.33 + h) % 1;
    ctx.globalAlpha = (1 - phase) * 0.45;
    ctx.fillStyle = '#48f59a';
    ctx.beginPath();
    ctx.arc(px + Math.sin(phase * 5 + i) * 3, py - phase * 18, 2.5 + phase * 3, 0, Math.PI * 2);
    ctx.fill();
  }
  ctx.restore();
}

function drawMineralCluster(g: SkinGeometry, x: number, y: number) {
  g.softGlow({x, y, rx: 16, ry: 8.5, color: '#38d9f5', alpha: 0.2});
  g.slopedBox({x, y, rx: 0.26, ry: 0.24, topRx: 0.16, topRy: 0.15, h: 4, shadow: 16, color: '#3a2d28'});
  g.crystal({x: x - 0.1, y: y + 0.04, z: 2, r: 0.13, h: 14, color: '#4ae0ff', glow: '#38d9f5'});
  g.crystal({x: x + 0.09, y: y - 0.03, z: 2, r: 0.11, h: 11, color: '#2bb8e8'});
  g.crystal({x: x + 0.02, y: y + 0.09, z: 1, r: 0.08, h: 8, color: '#7af0ff'});
}

function drawCanyonRock(g: SkinGeometry, x: number, y: number, h: number) {
  if (h > 0.62) {
    g.slopedBox({x, y, rx: 0.29, ry: 0.26, topRx: 0.15, topRy: 0.14, h: 11, shadow: 17, color: '#644434', stroke: '#36231a'});
    g.slopedBox({x: x + 0.05, y: y - 0.04, z: 11, rx: 0.14, ry: 0.13, topRx: 0.07, topRy: 0.07, h: 6, color: '#75503d'});
    return;
  }
  const rockCol = h > 0.3 ? '#563b2d' : '#4a3328';
  g.slopedBox({x, y, rx: 0.22, ry: 0.2, topRx: 0.12, topRy: 0.11, h: 6 + Math.round(h * 6), color: rockCol, stroke: '#2f1f18'});
}

const rockSprites = scenerySprites({ left: -40, top: -32, width: 62, height: 48 });

function rockVariant(h: number) {
  if (h > 0.62) return 'stack';
  return (h > 0.3 ? 'red' : 'dark') + Math.round(h * 6);
}

export function drawTree(g: SkinGeometry, prop: Position & { variant: number }, t: number) {
  const {x, y} = prop;
  const h = g.hash2(Math.round(x * 7), Math.round(y * 7));
  const cluster = g.vnoise(x * 0.19, y * 0.19);
  if (cluster > 0.72 && h > 0.84) { drawVespeneGeyser(g, x, y, h, t); return; }
  const mineral = cluster > 0.76;
  const paint = (kit: SkinGeometry, px: number, py: number) =>
    mineral ? drawMineralCluster(kit, px, py) : drawCanyonRock(kit, px, py, h);
  if (typeof document === 'undefined') { paint(g, x, y); return; }
  rockSprites(g, g.P(x, y), mineral ? 'mineral' : rockVariant(h), ctx => paint(buildSkinIsoKit({ ...g._env, ctx }), 0, 0));
}

export function drawWildFlora(g: SkinGeometry, item: Ruins['wildFlora'][number]) {
  const s = item.scale || 1;
  g.softGlow({x: item.x, y: item.y, rx: 12 * s, ry: 6 * s, color: '#72338f', alpha: 0.45});
  const [px, py] = g.P(item.x, item.y, 2);
  g.ctx.fillStyle = '#a356c4';
  g.ctx.beginPath();
  g.ctx.arc(px, py, 2.8 * s, 0, Math.PI * 2);
  g.ctx.fill();
}

export function drawRubbleStone(g: SkinGeometry, item: Ruins['rubble'][number]) {
  const s = item.scale || 1;
  g.box({x: item.x, y: item.y, rx: 0.15 * s, ry: 0.12 * s, h: 3.5 * s, color: '#484d58', stroke: '#22262e'});
}

export const SC_GROUND_HOOKS = Object.freeze({
  drawTerrain,
  drawGroundLayers,
  drawOrganicRoad,
  drawRegionalRoad,
  drawTree,
  drawWildFlora,
  drawRubbleStone,
});
