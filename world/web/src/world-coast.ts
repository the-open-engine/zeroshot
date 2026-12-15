/** Pure procedural continent coastline & continuous bathymetry model (zero DOM side effects). */
import { clampByte, lerp, qnoise, smoothstep } from './terrain-noise.js';
import type { TileWorldBounds } from './terrain-surface.js';
import type { Compound, MetaTower, RepoRoad, World } from './world-types.js';
import type { CoastLobe, WorldCoast } from './terrain-types.js';

export type { CoastLobe, WorldCoast };

export interface CoastSlice {
  lobes: CoastLobe[];
  roadSegs: number[][];
}

const SMOOTH_K = 8.6;
const ROAD_LAND_R = 6.2;
const FAR_SEA_PAD = 24;
const NOISE_BOUND = 4.6;

function smax(a: number, b: number, k: number) {
  const h = Math.max(k - Math.abs(a - b), 0) / k;
  return Math.max(a, b) + h * h * k * 0.25;
}

function decimateRoad(pts: number[][], out: number[][]) {
  if (pts.length < 2) return;
  let prev = pts[0];
  for (let i = 1; i < pts.length; i++) {
    const cur = pts[i];
    if (i < pts.length - 1 && Math.hypot(cur[0] - prev[0], cur[1] - prev[1]) < 2.8) continue;
    out.push([prev[0], prev[1], cur[0], cur[1]]);
    prev = cur;
  }
}

function collectCoastLobes(compounds: Compound[], freeNodes: World['freeNodes'], metas: MetaTower[]) {
  const lobes: CoastLobe[] = [];
  for (const c of compounds) {
    if (c.snap.founded) lobes.push({ sources: [c.townId], x: c.cx, y: c.cy, r: (c.clearing?.maxR ?? 4.5) + 8.0 });
  }
  for (const n of freeNodes) {
    const half = Math.hypot(n.bounds.x2 - n.bounds.x1, n.bounds.y2 - n.bounds.y1) * 0.5;
    lobes.push({ sources: [`free:${n.repo.name}`], x: n.cx, y: n.cy, r: Math.max(4, half) + 6.5 });
  }
  for (const m of metas) {
    if (m.visible) lobes.push({ sources: [m.townId], x: m.x, y: m.y, r: 7.4 });
  }
  return lobes;
}

function coveredByLobe(lobes: CoastLobe[], x: number, y: number, r: number) {
  for (const l of lobes) {
    if (Math.hypot(l.x - x, l.y - y) < Math.max(l.r, r) * 0.68) return true;
  }
  return false;
}

function bridgeSources(a: CoastLobe, b: CoastLobe) {
  return [...(a.sources ?? []), ...(b.sources ?? [])].sort();
}

/** Add bounded highland bridge lobes across enclosed interior pockets so inland hollows stay meadow without bloating large workspaces. */
function appendInteriorBridges(lobes: CoastLobe[]) {
  const baseCount = lobes.length;
  if (baseCount < 3) return;
  const maxAdded = Math.min(20, baseCount);
  let added = 0;
  for (let i = 0; i < baseCount && added < maxAdded; i++) {
    for (let j = i + 1; j < baseCount && added < maxAdded; j++) {
      const a = lobes[i], b = lobes[j];
      const dist = Math.hypot(b.x - a.x, b.y - a.y);
      const span = a.r + b.r;
      if (dist <= span * 0.62 || dist >= span * 1.18) continue;
      const mx = (a.x + b.x) * 0.5, my = (a.y + b.y) * 0.5;
      const mr = Math.max(4.5, dist * 0.34);
      if (coveredByLobe(lobes, mx, my, mr)) continue;
      lobes.push({ sources: bridgeSources(a, b), x: mx, y: my, r: mr });
      added++;
    }
  }
}

/** Build an organic coastal landmass envelope covering all founded villages, free nodes, metas, and ground roads. */
export function buildWorldCoast(
  compounds: Compound[],
  freeNodes: World['freeNodes'] = [],
  metas: MetaTower[] = [],
  repoRoads: RepoRoad[] = [],
): WorldCoast | null {
  const lobes = collectCoastLobes(compounds, freeNodes, metas);
  if (!lobes.length) return null;
  appendInteriorBridges(lobes);

  const roadSegs: number[][] = [];
  for (const road of repoRoads) {
    if (road.onGround) decimateRoad(road.pts, roadSegs);
  }

  let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
  for (const l of lobes) {
    minX = Math.min(minX, l.x - l.r); maxX = Math.max(maxX, l.x + l.r);
    minY = Math.min(minY, l.y - l.r); maxY = Math.max(maxY, l.y + l.r);
  }
  const key = lobes.map(l => `${Math.round(l.x)},${Math.round(l.y)},${Math.round(l.r)}`).join('|') + `#${roadSegs.length}`;
  return { key, lobes, roadSegs, minX, maxX, minY, maxY };
}

/** Domain-warped organic multi-octave shoreline displacement in world units. */
function coastWarpNoise(wx: number, wy: number) {
  const w = (qnoise(wx * 0.055 + 3.7, wy * 0.055 - 8.2) - 0.5) * 3.8;
  const x = wx + w;
  const y = wy - w * 0.85;
  const macro = (qnoise(x * 0.075 + 11.3, y * 0.075 - 7.1) - 0.5) * 5.2;
  const mid = (qnoise(x * 0.21 - 3.7, y * 0.21 + 5.9) - 0.5) * 2.2;
  return macro + mid;
}

function fastDistPtSeg(px: number, py: number, seg: number[]) {
  const ax = seg[0], ay = seg[1];
  const dx = seg[2] - ax, dy = seg[3] - ay;
  const l2 = dx * dx + dy * dy;
  if (l2 <= 0) {
    const ex = px - ax, ey = py - ay;
    return Math.sqrt(ex * ex + ey * ey);
  }
  let u = ((px - ax) * dx + (py - ay) * dy) / l2;
  if (u < 0) u = 0; else if (u > 1) u = 1;
  const ex = px - (ax + u * dx), ey = py - (ay + u * dy);
  return Math.sqrt(ex * ex + ey * ey);
}

/** Evaluate signed elevation against a pre-culled lobe/road slice (> 0 land, 0 shoreline, < 0 sea). */
export function landElevationSlice(slice: CoastSlice, wx: number, wy: number) {
  let elev = -1e9;
  const { lobes, roadSegs } = slice;
  for (let i = 0; i < lobes.length; i++) {
    const l = lobes[i];
    const dx = wx - l.x, dy = wy - l.y;
    const v = l.r - Math.sqrt(dx * dx + dy * dy);
    elev = elev < -1e8 ? v : smax(elev, v, SMOOTH_K);
  }
  for (let i = 0; i < roadSegs.length; i++) {
    const v = ROAD_LAND_R - fastDistPtSeg(wx, wy, roadSegs[i]);
    if (v > elev - SMOOTH_K) elev = smax(elev, v, 4.8);
  }
  return elev + coastWarpNoise(wx, wy);
}

/** Signed elevation in world units (> 0 land, 0 shoreline, < 0 sea). */
export function landElevation(coast: WorldCoast, wx: number, wy: number) {
  if (
    wx < coast.minX - FAR_SEA_PAD || wx > coast.maxX + FAR_SEA_PAD
    || wy < coast.minY - FAR_SEA_PAD || wy > coast.maxY + FAR_SEA_PAD
  ) {
    return -16;
  }
  return landElevationSlice(coast, wx, wy);
}

function farthestCornerDist(x: number, y: number, b: TileWorldBounds) {
  const dx = Math.max(Math.abs(x - b.minWx), Math.abs(x - b.maxWx));
  const dy = Math.max(Math.abs(y - b.minWy), Math.abs(y - b.maxWy));
  return Math.hypot(dx, dy);
}

function nearestBoxDist(x: number, y: number, b: TileWorldBounds) {
  const cx = x < b.minWx ? b.minWx : x > b.maxWx ? b.maxWx : x;
  const cy = y < b.minWy ? b.minWy : y > b.maxWy ? b.maxWy : y;
  return Math.hypot(x - cx, y - cy);
}

function boundsOutsideCoast(coast: WorldCoast, b: TileWorldBounds) {
  return b.maxWx < coast.minX - FAR_SEA_PAD || b.minWx > coast.maxX + FAR_SEA_PAD
    || b.maxWy < coast.minY - FAR_SEA_PAD || b.minWy > coast.maxY + FAR_SEA_PAD;
}

function segIntersectsBounds(seg: number[], b: TileWorldBounds, margin: number) {
  return Math.max(seg[0], seg[2]) + margin >= b.minWx
    && Math.min(seg[0], seg[2]) - margin <= b.maxWx
    && Math.max(seg[1], seg[3]) + margin >= b.minWy
    && Math.min(seg[1], seg[3]) - margin <= b.maxWy;
}

function collectNearRoadSegs(roadSegs: number[][], b: TileWorldBounds) {
  const margin = ROAD_LAND_R + FAR_SEA_PAD;
  const out: number[][] = [];
  for (const seg of roadSegs) {
    if (segIntersectsBounds(seg, b, margin)) out.push(seg);
  }
  return out;
}

/**
 * Classify a tile's world bounding box against the coastline:
 * - `'sea'` when completely out in deep ocean
 * - `'land'` when completely deep inland (above coastal transition everywhere)
 * - `CoastSlice` containing only lobes/roads near this tile
 *
 * Pass `flatInland: false` when the painter shades elevation inland; `'land'` is never returned then.
 */
export function sliceCoastForBounds(coast: WorldCoast, b: TileWorldBounds, options: { flatInland: false }): 'sea' | CoastSlice;
export function sliceCoastForBounds(coast: WorldCoast, b: TileWorldBounds, options?: { flatInland?: boolean }): 'sea' | 'land' | CoastSlice;
export function sliceCoastForBounds(coast: WorldCoast, b: TileWorldBounds, { flatInland = true }: { flatInland?: boolean } = {}) {
  if (boundsOutsideCoast(coast, b)) return 'sea';
  const lobes: CoastLobe[] = [];
  for (const l of coast.lobes) {
    if (flatInland && farthestCornerDist(l.x, l.y, b) < l.r - NOISE_BOUND - 2.6) return 'land';
    if (nearestBoxDist(l.x, l.y, b) <= l.r + FAR_SEA_PAD) lobes.push(l);
  }
  const roadSegs = collectNearRoadSegs(coast.roadSegs, b);
  return lobes.length || roadSegs.length ? { lobes, roadSegs } : 'sea';
}

/** Open water stays quiet at map scale. Near land the sun-facing coast breaks, and sheltered banks show through. */
export function writeOceanRgb(wx: number, wy: number, elev: number, out: [number, number, number], coastLit = 0) {
  const body = qnoise(wx * 0.048 + wy * 0.021, wy * 0.054 - wx * 0.016);
  const swell = qnoise(wx * 0.10 + wy * 0.06 + body * 1.8, wy * 0.19 - wx * 0.13 + body);
  const light = smoothstep(0.39, 0.65, swell) * (0.35 + body * 0.65);
  let r = 30 + body * 7 + light * 3;
  let g = 76 + body * 12 + light * 7;
  let b = 107 + body * 13 + light * 7;

  const depth = -elev;
  if (depth < 5) {
    const bank = qnoise(wx * 0.14 + 7.1, wy * 0.13 - 3.6);
    const exposure = smoothstep(-0.45, 0.65, coastLit);
    const shelter = (1 - exposure) * smoothstep(0.28, 0.8, bank);
    const reach = 0.55 + shelter * 3.5;
    const shelf = 1 - smoothstep(reach * 0.58, reach, depth);
    const nearSand = 1 - smoothstep(reach * 0.11, reach * 0.36, depth);
    r += (9 + 10 * shelter) * shelf + (12 + 10 * shelter) * nearSand;
    g += (14 + 11 * shelter) * shelf + (13 + 9 * shelter) * nearSand;
    b += (8 + 5 * shelter) * shelf + 7 * nearSand;

    if (depth < 0.4) {
      const chop = qnoise(wx * 0.76 + 2.8, wy * 0.58 - 1.4);
      const crest = 0.055 + bank * 0.14 + chop * 0.05;
      const foam = exposure * smoothstep(0.35, 0.76, chop) * (1 - smoothstep(0.012, 0.09, Math.abs(depth - crest)));
      r = lerp(r, 206, foam);
      g = lerp(g, 220, foam);
      b = lerp(b, 208, foam);
    }
  }
  out[0] = clampByte(r);
  out[1] = clampByte(g);
  out[2] = clampByte(b);
}

/** Pure continuous ocean RGB sampler for a world coordinate and signed elevation (< 0). */
export function sampleOceanRgb(wx: number, wy: number, elev: number): [number, number, number] {
  const out: [number, number, number] = [0, 0, 0];
  writeOceanRgb(wx, wy, elev, out);
  return out;
}

/** Map a world tile `(x, y)` to a coastal/sea RGB pixel, or `null` for standard inland meadow. */
export function sampleCoastTileRgb(coast: WorldCoast, x: number, y: number, meadowNoise: number): [number, number, number] | null {
  const wx = x + 0.5, wy = y + 0.5;
  const elev = landElevation(coast, wx, wy);
  if (elev >= 2.2) return null;
  if (elev >= 0.78) {
    const t = smoothstep(0.78, 2.2, elev);
    const baseG = lerp(164, 148, t) + (meadowNoise - 0.5) * 14;
    const baseR = lerp(168, 118, t) + (meadowNoise - 0.5) * 12;
    const baseB = lerp(108, 78, t) + (meadowNoise - 0.5) * 8;
    return [clampByte(baseR), clampByte(baseG), clampByte(baseB)];
  }
  if (elev >= 0) {
    const wet = smoothstep(0, 0.24, elev);
    const grain = (qnoise(wx * 1.6, wy * 1.6) - 0.5) * 12;
    return [
      clampByte(lerp(168, 218, wet) + grain),
      clampByte(lerp(152, 202, wet) + grain * 0.92),
      clampByte(lerp(118, 160, wet) + grain * 0.75),
    ];
  }
  return sampleOceanRgb(wx, wy, elev);
}
