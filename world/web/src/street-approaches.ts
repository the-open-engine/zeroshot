import { type TownId } from './repository-bindings.js';
import type { Circle, District, Site } from './layout/types';
import type { Compound, World } from './world-types';
import { appendUniquePoint } from './ground-route';
import { townRx, townWallR } from './math';

export interface PipelineSpur {
  kind: 'backlog' | 'pr' | 'merge' | 'gate';
  pts: number[][];
  branched: boolean;
}

export interface StreetMeta {
  branched: Set<number[][]>;
  siteSpurs: WeakMap<Site, { pts: number[][]; branched: boolean }[]>;
  pipelineSpurs: WeakMap<Compound, PipelineSpur[]>;
  outpostSpurs: WeakMap<Compound, OutpostSpur[]>;
}

export interface OutpostSpur {
  pts: number[][];
  branched: boolean;
  /** The building the track runs up to. */
  stop: Circle;
}

/** Continue the last few steps from the traffic lane to the nearest frontage. */
export function frontage(edge: number[], plots: Circle[]) {
  let gap = Infinity;
  let target = edge;
  for (const p of plots) {
    const dx = edge[0] - p.x, dy = edge[1] - p.y;
    const len = Math.hypot(dx, dy);
    const step = len - p.r;
    if (step >= gap || step <= 0) continue;
    gap = step;
    target = [p.x + dx / len * p.r, p.y + dy / len * p.r];
  }
  return target;
}

/** Where a district's street ends: the door of the building nearest it. Agents keep off the step to it. */
export function districtDoorPoint(d: District) {
  if (!d.road.length) return null;
  const plots = d.subs.map(b => ({ x: b.x, y: b.y, r: Math.hypot(b.rx, b.ry) + 0.12 }));
  return frontage(d.road.at(-1)!, plots);
}

function districtDoor(d: District) {
  const door = districtDoorPoint(d);
  if (door) d.road = [...d.road, door];
}

/** Tuck the rendered street end cleanly under the nearest rectangular building wall (flush even in L2 cutaway). */
function buildingWallDock(edge: number[], subs: District['subs']) {
  let bestDist = Infinity;
  let target: number[] | undefined;
  for (const b of subs) {
    const cx = Math.max(b.x - b.rx, Math.min(b.x + b.rx, edge[0]));
    const cy = Math.max(b.y - b.ry, Math.min(b.y + b.ry, edge[1]));
    const dist = Math.hypot(edge[0] - cx, edge[1] - cy);
    if (dist >= bestDist) continue;
    bestDist = dist;
    const tx = b.x - cx, ty = b.y - cy;
    const len = Math.hypot(tx, ty);
    const tuck = Math.min(0.14, Math.min(b.rx, b.ry) * 0.42);
    target = len > 1e-4 ? [cx + (tx / len) * tuck, cy + (ty / len) * tuck] : [cx, cy];
  }
  return target;
}

/** Where a road from `edge` meets the town: at a wall gate, or at the hall's frontage. */
export function townGate(comp: Compound, edge: number[]) {
  const wall = townWallR(comp.maturity);
  const dx = edge[0] - comp.cx, dy = edge[1] - comp.cy;
  if (wall) {
    const reach = wall + 0.12;
    return Math.abs(dx) > Math.abs(dy) ? [comp.cx + Math.sign(dx) * reach, comp.cy] : [comp.cx, comp.cy + Math.sign(dy) * reach];
  }
  const rx = townRx(comp.maturity);
  const r = Math.min(rx * 1.05, rx + 0.28);
  return frontage(edge, [{ x: comp.cx, y: comp.cy, r }]);
}

function extendRoad(road: number[][], start?: number[], end?: number[]) {
  if (road.length < 2) return road;
  const out: number[][] = [];
  if (start) appendUniquePoint(out, start);
  for (const pt of road) appendUniquePoint(out, pt);
  if (end) appendUniquePoint(out, end);
  return out;
}

function workApproaches(c: Compound, meta?: StreetMeta) {
  if (c.camp?.road.length) {
    const road = c.camp.road;
    const start = meta?.branched.has(road) ? undefined : townGate(c, road[0]);
    c.camp.renderRoad = extendRoad(road, start, frontage(road.at(-1)!, [{ ...c.camp, r: 0.35 }]));
  }
  for (const s of c.sites) {
    const stops = [{ ...s, r: 0.55 }, ...c.secondaryScaffolds.filter(sc => sc.k === s.k).map(sc => ({ ...sc, r: 0.42 }))];
    const spurs = meta?.siteSpurs.get(s);
    s.renderRoads = s.allRoads.map((road, i) => {
      const spur = spurs?.[i];
      const base = spur && spur.pts.length >= 2 ? spur.pts : road;
      if (base.length < 2) return base;
      const start = spur?.branched ? undefined : townGate(c, base[0]);
      const end = stops[i] ? frontage(base.at(-1)!, [stops[i]]) : undefined;
      return extendRoad(base, start, end);
    });
    if (s.camp?.road.length) {
      const road = s.camp.road;
      s.camp.renderRoad = extendRoad(
        road,
        frontage(road[0], [{ ...s, r: 0.6 }]),
        frontage(road.at(-1)!, [{ ...s.camp, r: 0.35 }]),
      );
    }
  }
}

function pipelinePad(p: NonNullable<Compound['pipeline']>, kind: PipelineSpur['kind'], edge: number[]) {
  const spec = kind === 'backlog' ? (p.backlogDepot && { node: p.backlogDepot, r: 0.65 })
    : kind === 'pr' ? (p.prYard && { node: p.prYard, r: 0.80 })
      : kind === 'gate' ? (p.mergeGate && { node: p.mergeGate, r: 0.55 }) : null;
  return spec ? frontage(edge, [{ x: spec.node.x, y: spec.node.y, r: spec.r }]) : undefined;
}

function pipelineApproaches(c: Compound, meta?: StreetMeta) {
  const routes = c.pipelineRoutes;
  const p = c.pipeline;
  if (!routes?.length || !p) return;
  for (const r of routes) {
    if (r.pts.length < 2) continue;
    const first = r.pts[0], last = r.pts.at(-1)!;
    if (r.kind === 'backlog') r.pts = extendRoad(r.pts, pipelinePad(p, 'backlog', first), townGate(c, last));
    else if (r.kind === 'pr') r.pts = extendRoad(r.pts, townGate(c, first), pipelinePad(p, 'pr', last));
    else if (r.kind === 'gate') r.pts = extendRoad(r.pts, pipelinePad(p, 'gate', first), townGate(c, last));
    else if (r.kind === 'merge') r.pts = extendRoad(r.pts, pipelinePad(p, 'pr', first), pipelinePad(p, 'gate', last));
  }
  const spurs = meta?.pipelineSpurs.get(c);
  if (!spurs) { c.pipelineRoads = routes.map(r => r.pts); return; }
  c.pipelineRoads = spurs.filter(s => s.pts.length >= 2).map(s => {
    const start = s.branched ? undefined : townGate(c, s.pts[0]);
    const end = pipelinePad(p, s.kind, s.pts.at(-1)!);
    return extendRoad(s.pts, start, end);
  });
}

export function applyOutpostApproaches(c: Compound, meta?: StreetMeta) {
  const spurs = meta?.outpostSpurs.get(c);
  if (!spurs) return;
  c.outpostRoads = spurs.map(s => extendRoad(s.pts, s.branched ? undefined : townGate(c, s.pts[0]), frontage(s.pts.at(-1)!, [s.stop])));
}

export function applyCompoundApproaches(c: Compound, meta?: StreetMeta) {
  for (const d of c.districts) {
    const isBranched = Boolean(meta?.branched.has(d.road));
    districtDoor(d);
    if (d.road.length < 2) continue;
    const start = isBranched ? undefined : townGate(c, d.road[0]);
    const wallEnd = buildingWallDock(d.road.at(-1)!, d.subs);
    d.renderRoad = extendRoad(d.road, start, wallEnd);
  }
  workApproaches(c, meta);
  pipelineApproaches(c, meta);
  applyOutpostApproaches(c, meta);
}

export function streetApproaches(
  compounds: Map<TownId, Compound>,
  roads: World['repoRoads'],
  freeNodes: World['freeNodes'],
  meta?: StreetMeta,
  skipCompounds?: Set<Compound>,
) {
  for (const c of compounds.values()) {
    if (!skipCompounds?.has(c)) applyCompoundApproaches(c, meta);
  }
  for (const r of roads) if (r.onGround && r.pts.length >= 2) highwaySurface(r);
  for (const n of freeNodes) n.districts.forEach(districtDoor);
}

/** A highway draws its own stretch, running on into the gate at each end it does not hand over to a trunk. */
function highwaySurface(r: World['repoRoads'][number]) {
  const own = r.ownPts ?? r.pts;
  const start = r.joins?.from ? undefined : townGate(r.fromComp, own[0]);
  const end = r.joins?.to ? undefined : townGate(r.toComp, own.at(-1)!);
  r.renderPts = extendRoad(own, start, end);
}
