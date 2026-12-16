/** Pure street-stitched routing, sublinear speed curves, and polyline sampling for real agent motion. */
import { type TownId } from './repository-bindings.js';
import type { Compound, RepoRoad, World } from './world-types.js';
import { distPtSeg, townFootprintR } from './math.js';

export type TravelRegime = 'room' | 'town' | 'world';

export interface RouteEndpoint {
  x: number;
  y: number;
  townId: TownId;
  districtName?: string;
}

export interface AgentPath {
  pts: [number, number][];
  cumLen: number[];
  totalLen: number;
  regime: TravelRegime;
}

export interface PathSample {
  x: number;
  y: number;
  dx: number;
  dy: number;
}

function clamp(v: number, lo: number, hi: number) {
  return Math.max(lo, Math.min(hi, v));
}

function dedupePoints(raw: [number, number][]): [number, number][] {
  const out: [number, number][] = [];
  for (const pt of raw) {
    const prev = out[out.length - 1];
    if (!prev || Math.hypot(pt[0] - prev[0], pt[1] - prev[1]) > 0.06) out.push(pt);
  }
  return out;
}

function buildArcAroundCore(a: [number, number], b: [number, number], comp: Compound): [number, number][] {
  const r = townFootprintR(comp.maturity) + 0.62;
  if (distPtSeg(comp.cx, comp.cy, [a[0], a[1], b[0], b[1]]) >= r) return [];
  const angA = Math.atan2(a[1] - comp.cy, a[0] - comp.cx);
  const angB = Math.atan2(b[1] - comp.cy, b[0] - comp.cx);
  let delta = angB - angA;
  while (delta > Math.PI) delta -= Math.PI * 2;
  while (delta < -Math.PI) delta += Math.PI * 2;
  const steps = Math.max(2, Math.min(5, Math.ceil(Math.abs(delta) / 0.65)));
  const pts: [number, number][] = [];
  for (let i = 1; i < steps; i++) {
    const ang = angA + (delta * i) / steps;
    pts.push([comp.cx + Math.cos(ang) * r, comp.cy + Math.sin(ang) * r]);
  }
  return pts;
}

function appendSegmentWithDetour(out: [number, number][], next: [number, number], comp: Compound) {
  const prev = out[out.length - 1];
  if (prev) {
    for (const pt of buildArcAroundCore(prev, next, comp)) out.push(pt);
  }
  out.push(next);
}

function findRepoRoad(roads: RepoRoad[], fromTownId: TownId, toTownId: TownId) {
  for (const road of roads) {
    if (!road.onGround || road.pts.length < 2) continue;
    if (road.fromTownId === fromTownId && road.toTownId === toTownId) return { road, reverse: false };
    if (road.fromTownId === toTownId && road.toTownId === fromTownId) return { road, reverse: true };
  }
  return null;
}

function buildCrossRepoPoints(world: World, from: RouteEndpoint, to: RouteEndpoint): [number, number][] {
  const hit = findRepoRoad(world.repoRoads, from.townId, to.townId);
  if (hit) {
    const mid = hit.reverse ? [...hit.road.pts].reverse() : hit.road.pts;
    // Join the road where it passes nearest: an agent turned round halfway along walks on, not back to where it set off.
    const near = closestIndex(mid, from.x, from.y);
    const rest = mid.slice(near.idx);
    const direct = Math.hypot(to.x - from.x, to.y - from.y);
    const joinToEnd = Math.hypot(to.x - mid[near.idx][0], to.y - mid[near.idx][1]);
    if (rest.length >= 2 && direct > near.dist + 1.5 && near.dist < direct * 0.45 && joinToEnd < direct + 4) {
      return dedupePoints([[from.x, from.y], ...rest.map((p): [number, number] => [p[0], p[1]]), [to.x, to.y]]);
    }
    return dedupePoints([[from.x, from.y], [to.x, to.y]]);
  }
  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const len = Math.hypot(dx, dy) || 1;
  const bow = Math.min(4.2, len * 0.14);
  const cx = (from.x + to.x) * 0.5 - (dy / len) * bow;
  const cy = (from.y + to.y) * 0.5 + (dx / len) * bow;
  const pts: [number, number][] = [];
  const steps = 8;
  for (let i = 0; i <= steps; i++) {
    const u = i / steps;
    const inv = 1 - u;
    pts.push([inv * inv * from.x + 2 * inv * u * cx + u * u * to.x, inv * inv * from.y + 2 * inv * u * cy + u * u * to.y]);
  }
  return dedupePoints(pts);
}

function closestIndex(pts: number[][], x: number, y: number) {
  let best = 0;
  let bestD = Infinity;
  for (let i = 0; i < pts.length; i++) {
    const d = Math.hypot(pts[i][0] - x, pts[i][1] - y);
    if (d < bestD) { bestD = d; best = i; }
  }
  return { idx: best, dist: bestD };
}

function appendFromRoad(raw: [number, number][], road: number[][] | undefined, from: RouteEndpoint) {
  if (!road || road.length < 2) return;
  const near = closestIndex(road, from.x, from.y);
  if (near.dist >= 2.6 || near.idx <= 0) return;
  for (let i = near.idx; i >= 0; i--) raw.push([road[i][0], road[i][1]]);
}

function appendToRoad(raw: [number, number][], road: number[][] | undefined, to: RouteEndpoint, comp: Compound) {
  if (!road || road.length < 2) {
    appendSegmentWithDetour(raw, [to.x, to.y], comp);
    return;
  }
  // Join the street where it passes nearest, unless that cuts across the town core, rather than at its far end.
  const cur = raw[raw.length - 1];
  const near = closestIndex(road, cur[0], cur[1]);
  const clearCore = distPtSeg(comp.cx, comp.cy, [cur[0], cur[1], road[near.idx][0], road[near.idx][1]]) >= townFootprintR(comp.maturity) + 0.62;
  const startIdx = near.idx > 0 && clearCore ? near.idx : 0;
  appendSegmentWithDetour(raw, [road[startIdx][0], road[startIdx][1]], comp);
  for (let i = startIdx + 1; i < road.length; i++) raw.push([road[i][0], road[i][1]]);
  raw.push([to.x, to.y]);
}

function isDirectTownHop(comp: Compound, from: RouteEndpoint, to: RouteEndpoint, directDist: number) {
  const coreR = townFootprintR(comp.maturity) + 0.52;
  const local = directDist < 3.4 || Boolean(from.districtName && from.districtName === to.districtName);
  return local && distPtSeg(comp.cx, comp.cy, [from.x, from.y, to.x, to.y]) > coreR;
}

function buildTownPoints(comp: Compound, from: RouteEndpoint, to: RouteEndpoint, directDist: number): [number, number][] {
  if (isDirectTownHop(comp, from, to, directDist)) return [[from.x, from.y], [to.x, to.y]];
  const fromRoad = from.districtName ? comp.districtMap.get(from.districtName)?.road : undefined;
  const toRoad = to.districtName ? comp.districtMap.get(to.districtName)?.road : undefined;
  const raw: [number, number][] = [[from.x, from.y]];
  appendFromRoad(raw, fromRoad, from);
  appendToRoad(raw, toRoad, to, comp);
  return dedupePoints(raw);
}

function smoothPolyline(pts: [number, number][], passes: number): [number, number][] {
  let cur = pts;
  for (let pass = 0; pass < passes; pass++) {
    if (cur.length < 3) break;
    const next: [number, number][] = [cur[0]];
    for (let i = 0; i < cur.length - 1; i++) {
      const a = cur[i];
      const b = cur[i + 1];
      if (i > 0) next.push([a[0] * 0.75 + b[0] * 0.25, a[1] * 0.75 + b[1] * 0.25]);
      if (i < cur.length - 2) next.push([a[0] * 0.25 + b[0] * 0.75, a[1] * 0.25 + b[1] * 0.75]);
    }
    next.push(cur[cur.length - 1]);
    cur = next;
  }
  return cur;
}

function compilePath(pts: [number, number][], regime: TravelRegime, smooth = false): AgentPath {
  const base = pts.length >= 2 ? pts : [pts[0] || [0, 0], pts[0] || [0, 0]];
  const clean = smooth && base.length >= 3 ? smoothPolyline(base, 2) : base;
  const cumLen = [0];
  let total = 0;
  for (let i = 1; i < clean.length; i++) {
    total += Math.hypot(clean[i][0] - clean[i - 1][0], clean[i][1] - clean[i - 1][1]);
    cumLen.push(total);
  }
  return { pts: clean, cumLen, totalLen: total, regime };
}

export function buildAgentPath(world: World, from: RouteEndpoint, to: RouteEndpoint): AgentPath {
  const directDist = Math.hypot(to.x - from.x, to.y - from.y);
  if (from.townId !== to.townId) {
    return compilePath(buildCrossRepoPoints(world, from, to), 'world', true);
  }
  if (directDist < 2.2) {
    return compilePath([[from.x, from.y], [to.x, to.y]], 'room', false);
  }
  const comp = world.compounds.find(c => c.townId === to.townId);
  const pts = comp ? buildTownPoints(comp, from, to, directDist) : [[from.x, from.y], [to.x, to.y]] as [number, number][];
  return compilePath(pts, directDist > 22 ? 'world' : 'town', true);
}

export function updatePathEnd(path: AgentPath, x: number, y: number): AgentPath {
  const last = path.pts[path.pts.length - 1];
  if (Math.hypot(last[0] - x, last[1] - y) < 0.02) return path;
  const pts = path.pts.slice();
  pts[pts.length - 1] = [x, y];
  return compilePath(pts, path.regime, false);
}

/** Calm AoE/RimWorld walking pace across room, town, and cross-repo regimes. */
export function travelDuration(totalLen: number, regime: TravelRegime, retargeted: boolean): number {
  let base: number;
  if (regime === 'room') {
    base = clamp(totalLen / 2.2, 0.45, 1.05);
  } else if (regime === 'world') {
    base = clamp(1.55 + totalLen * 0.022, 1.75, 2.95);
  } else {
    base = clamp(0.65 + totalLen / 3.4, 0.85, 3.20);
  }
  return retargeted ? Math.min(2.1, base * 0.80) : base;
}

/** Cubic slow-in / slow-out curve with zero velocity at departure and arrival. */
export function easeTravel(u: number): number {
  const c = clamp(u, 0, 1);
  return c < 0.5 ? 4 * c * c * c : 1 - Math.pow(-2 * c + 2, 3) / 2;
}

/** Unit screen-space direction vector for an isometric world-space velocity `(dx, dy)`. */
export function isoScreenDir(dx: number, dy: number): [number, number] {
  const vx = (dx - dy) * 32;
  const vy = (dx + dy) * 16;
  const len = Math.hypot(vx, vy) || 1;
  return [vx / len, vy / len];
}

function pointAtDist(pts: [number, number][], cumLen: number[], dist: number): [number, number] {
  let seg = 0;
  for (let i = 1; i < cumLen.length; i++) {
    seg = i - 1;
    if (cumLen[i] >= dist) break;
  }
  const a = pts[seg];
  const b = pts[seg + 1];
  const segLen = cumLen[seg + 1] - cumLen[seg];
  const u = segLen > 1e-6 ? (dist - cumLen[seg]) / segLen : 0;
  return [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u];
}

export function sampleAgentPath(path: AgentPath, dist: number): PathSample {
  const { pts, cumLen, totalLen } = path;
  if (totalLen <= 1e-6 || pts.length < 2) {
    return { x: pts[0][0], y: pts[0][1], dx: 1, dy: 0 };
  }
  const d = clamp(dist, 0, totalLen);
  const [x, y] = pointAtDist(pts, cumLen, d);
  const look = Math.min(0.4, totalLen * 0.18);
  const [ax, ay] = pointAtDist(pts, cumLen, Math.max(0, d - look * 0.35));
  const [bx, by] = pointAtDist(pts, cumLen, Math.min(totalLen, d + look * 0.65));
  const vx = bx - ax;
  const vy = by - ay;
  const len = Math.hypot(vx, vy) || 1;
  return { x, y, dx: vx / len, dy: vy / len };
}
