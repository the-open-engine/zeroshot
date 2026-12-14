/** Pure road polylines and which relations get a highway on the ground. */
import { type TownId } from '../repository-bindings.js';
import type { Factory, Relation } from '../factory-types.js';
import type { Position } from './types.js';
import type { Compound } from '../world-types.js';
import { endpointTownId, roadIdOf } from '../road-relations.js';
import { prng, strSeed } from '../math.js';

export function samplePolyline(pts: number[][], u: number) {
  if (!pts.length) return [0, 0];
  if (pts.length === 1) return pts[0];
  const scaled = Math.max(0, Math.min(1, u)) * (pts.length - 1);
  const i = Math.min(pts.length - 2, Math.floor(scaled));
  const f = scaled - i;
  return [pts[i][0] + (pts[i + 1][0] - pts[i][0]) * f, pts[i][1] + (pts[i + 1][1] - pts[i][1]) * f];
}

export function makeRegionalRoad(ax: number, ay: number, bx: number, by: number, seedKey: string) {
  const dx = bx - ax;
  const dy = by - ay;
  const len = Math.hypot(dx, dy) || 1;
  const nx = -dy / len;
  const ny = dx / len;
  const rnd = prng(strSeed(seedKey + ':regional'));
  const bend = (rnd() - 0.5) * Math.min(2.4, len * 0.13);
  const wobble = (rnd() - 0.5) * Math.min(0.85, len * 0.045);
  const steps = 8;
  const pts = [];
  for (let i = 0; i <= steps; i++) {
    const u = i / steps;
    const arch = Math.sin(u * Math.PI) * bend + Math.sin(u * Math.PI * 2) * wobble;
    pts.push([ax + dx * u + nx * arch, ay + dy * u + ny * arch]);
  }
  return pts;
}

interface RoadNode { townId: TownId; cx: number; cy: number }
interface RoadCandidate<N extends RoadNode = RoadNode> { r: Relation; a: N; b: N }
function sortRoadCandidates<T extends RoadCandidate>(candidates: T[]) {
  return candidates.slice().sort((x, y) =>
    ((y.r.submodule ? 1 : 0) - (x.r.submodule ? 1 : 0))
    || ((y.r.weight || 0) - (x.r.weight || 0))
    || x.r.from.localeCompare(y.r.from)
    || x.r.to.localeCompare(y.r.to));
}

function roadVitality(a: Compound, b: Compound) {
  return {
    live: a.vitality >= 0.8 || b.vitality >= 0.8 || a.isWorking || b.isWorking,
    dormancy: Math.min(a.dormancy || 0, b.dormancy || 0),
    ruin: Math.min(a.ruin || 0, b.ruin || 0),
  };
}

function materializeRoad(entry: RoadCandidate<Compound>, backboneIds: Set<string>) {
  const { r, a, b } = entry;
  const id = roadIdOf(r);
  const inBackbone = backboneIds.has(id);
  const onGround = inBackbone;
  const pts = makeRegionalRoad(a.cx, a.cy, b.cx, b.cy, id);
  return {
    id, r, fromTownId: a.townId, toTownId: b.townId, fromComp: a, toComp: b, pts, mid: samplePolyline(pts, 0.5),
    inBackbone, onGround, ...roadVitality(a, b),
    grade: r.grade ?? 0, kind: r.kind || 'reference',
  };
}

/** Two towns, either way round, as town placement records the highways between them. */
export const pairKey = (a: TownId, b: TownId) => JSON.stringify([a, b].sort());

/** The highways on the ground, as town placement chose them, each on the strongest relation between its two towns. */
function selectBackboneIds(ordered: RoadCandidate[], roads: Set<string>) {
  const ids = new Set<string>();
  const paired = new Set<string>();
  for (const { r, a, b } of ordered) {
    const pair = pairKey(a.townId, b.townId);
    if (paired.has(pair) || !roads.has(pair)) continue;
    paired.add(pair);
    ids.add(roadIdOf(r));
  }
  return ids;
}

function groundRelations(factories: Factory[], centers: Map<TownId, Position>, rels: Relation[], roads: Set<string>) {
  const candidates: RoadCandidate[] = [];
  for (const r of rels) {
    const a = endpointTownId(factories, r, 'from');
    const b = endpointTownId(factories, r, 'to');
    const pa = centers.get(a), pb = centers.get(b);
    if (pa && pb && a !== b) candidates.push({ r, a: { townId: a, cx: pa.x, cy: pa.y }, b: { townId: b, cx: pb.x, cy: pb.y } });
  }
  const ordered = sortRoadCandidates(candidates);
  const backboneIds = selectBackboneIds(ordered, roads);
  return ordered.filter(c => backboneIds.has(roadIdOf(c.r))).map(c => ({ from: c.a.townId, to: c.b.townId }));
}

/** Bearing from each town to every town it will share a highway with. */
export function highwayBearings(factories: Factory[], centers: Map<TownId, Position>, rels: Relation[], roads: Set<string>) {
  const out = new Map<TownId, number[]>();
  const add = (townId: TownId, to: TownId) => {
    const a = centers.get(townId)!, b = centers.get(to)!;
    const list = out.get(townId) ?? [];
    list.push(Math.atan2(b.y - a.y, b.x - a.x));
    out.set(townId, list);
  };
  for (const { from, to } of groundRelations(factories, centers, rels, roads)) { add(from, to); add(to, from); }
  return out;
}

export function buildRepoRoads(factories: Factory[], compounds: Map<TownId, Compound>, visRels: Relation[], roads: Set<string>) {
  const candidates: RoadCandidate<Compound>[] = [];
  for (const r of visRels) {
    const a = compounds.get(endpointTownId(factories, r, 'from'));
    const b = compounds.get(endpointTownId(factories, r, 'to'));
    if (a?.snap.founded && b?.snap.founded && a.townId !== b.townId) candidates.push({ r, a, b });
  }
  const ordered = sortRoadCandidates(candidates);
  const backboneIds = selectBackboneIds(ordered, roads);
  return ordered.map(entry => materializeRoad(entry, backboneIds));
}
