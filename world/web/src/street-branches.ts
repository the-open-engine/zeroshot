/** Pure segment crossing & projection helpers. */
import type { Anchor, SettlementNetwork, TrunkRoad } from './street-network';
import { EXIT_PAD, GAP, type RoadPlot } from './ground-route';

function orient(a: number[], b: number[], c: number[]) {
  return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
}

/** Squared distance from point `(px, py)` to segment `(a, b)` without allocating a 4-tuple. */
export function distPtSegSq(px: number, py: number, a: number[], b: number[]) {
  const vx = b[0] - a[0], vy = b[1] - a[1], wx = px - a[0], wy = py - a[1];
  const l2 = vx * vx + vy * vy;
  const u = l2 > 0 ? Math.max(0, Math.min(1, (wx * vx + wy * vy) / l2)) : 0;
  const rx = wx - vx * u, ry = wy - vy * u;
  return rx * rx + ry * ry;
}

const TOUCH_SQ = 0.06 * 0.06;
function touchesSegment(pt: number[], a: number[], b: number[]) {
  return distPtSegSq(pt[0], pt[1], a, b) < TOUCH_SQ;
}

export function strictSegmentsCross(a: number[], b: number[], c: number[], d: number[]) {
  // Fast AABB and orientation reject before checking endpoint-touch tolerances.
  if (Math.max(a[0], b[0]) < Math.min(c[0], d[0]) || Math.max(c[0], d[0]) < Math.min(a[0], b[0])
    || Math.max(a[1], b[1]) < Math.min(c[1], d[1]) || Math.max(c[1], d[1]) < Math.min(a[1], b[1])) {
    return false;
  }
  const o1 = orient(a, b, c), o2 = orient(a, b, d);
  if (o1 * o2 >= -1e-6) return false;
  const o3 = orient(c, d, a), o4 = orient(c, d, b);
  if (o3 * o4 >= -1e-6) return false;
  return !touchesSegment(a, c, d) && !touchesSegment(b, c, d) && !touchesSegment(c, a, b) && !touchesSegment(d, a, b);
}

/** How close a branch may run to the street it leaves before it counts as running along it. */
const HUG = 0.4;

/** Walk a street's segments with each one's direction and how far along the street from the hall it starts. */
export function eachSegment(road: TrunkRoad, visit: (seg: { a: number[]; b: number[]; i: number; len: number; tx: number; ty: number; along: number }) => void) {
  let along = road.baseDist;
  for (let i = 1; i < road.pts.length; i++) {
    const a = road.pts[i - 1], b = road.pts[i];
    const len = Math.hypot(b[0] - a[0], b[1] - a[1]);
    if (len < 1e-4) continue;
    visit({ a, b, i, len, tx: (b[0] - a[0]) / len, ty: (b[1] - a[1]) / len, along });
    along += len;
  }
}

export function anchorNear(road: TrunkRoad, pt: number[]): Anchor & { d: number } {
  let best: Anchor & { d: number } = { road, segIdx: 0, x: road.pts[0][0], y: road.pts[0][1], tx: 1, ty: 0, distToHall: road.baseDist, d: Infinity };
  eachSegment(road, ({ a, i, len, tx, ty, along }) => {
    const u = Math.max(0, Math.min(len, (pt[0] - a[0]) * tx + (pt[1] - a[1]) * ty));
    const x = a[0] + tx * u, y = a[1] + ty * u;
    const d = Math.hypot(pt[0] - x, pt[1] - y);
    if (d < best.d) best = { road, segIdx: i - 1, x, y, tx, ty, distToHall: along + u, d };
  });
  return best;
}

/** A branch routed round an obstacle can start by running back along its street: it leaves the street where it turns away instead. */
export function leaveHost(net: SettlementNetwork, anchor: Anchor, pts: number[][]) {
  let k = 0;
  for (let i = 1; i < pts.length - 1 && anchorNear(anchor.road, pts[i]).d <= HUG; i++) k = i;
  if (k === 0) return { anchor, pts };
  const { d: _d, ...moved } = anchorNear(anchor.road, pts[k]);
  if (Math.hypot(moved.x - net.center.x, moved.y - net.center.y) < net.center.r + GAP + 0.85) return { anchor, pts };
  return { anchor: moved, pts: [[moved.x, moved.y], ...pts.slice(k + 1)] };
}

function crossingPoint(a: number[], b: number[], c: number[], d: number[]) {
  const o1 = orient(c, d, a), o2 = orient(c, d, b);
  const t = o1 / (o1 - o2);
  return { t, pt: [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t] };
}

export interface RoadBox { minX: number; minY: number; maxX: number; maxY: number }

export function polylineBox(pts: number[][]): RoadBox {
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
  for (let i = 0; i < pts.length; i++) {
    const x = pts[i][0], y = pts[i][1];
    if (x < minX) minX = x;
    if (x > maxX) maxX = x;
    if (y < minY) minY = y;
    if (y > maxY) maxY = y;
  }
  return { minX, minY, maxX, maxY };
}

export function boxesOverlap(a: RoadBox, b: RoadBox, pad = 0) {
  return a.maxX + pad >= b.minX && b.maxX + pad >= a.minX && a.maxY + pad >= b.minY && b.maxY + pad >= a.minY;
}

function crossingsOnRoad(pts: number[][], r: TrunkRoad, host?: { road: TrunkRoad; segIdx: number }) {
  let hits = 0;
  for (let q = 1; q < r.pts.length; q++) {
    for (let p = 1; p < pts.length; p++) {
      if (host && p === 1 && r === host.road && Math.abs(q - 1 - host.segIdx) <= 1) continue;
      if (strictSegmentsCross(pts[p - 1], pts[p], r.pts[q - 1], r.pts[q])) hits++;
    }
  }
  return hits;
}

export function countCrossings(pts: number[][], roads: TrunkRoad[], host?: { road: TrunkRoad; segIdx: number }) {
  let hits = 0;
  const ptsBox = polylineBox(pts);
  for (let ri = 0; ri < roads.length; ri++) {
    const r = roads[ri];
    if (!r.box || boxesOverlap(ptsBox, r.box)) hits += crossingsOnRoad(pts, r, host);
  }
  return hits;
}

const CROWD_R = 1.15;
const CROWD_R2 = CROWD_R * CROWD_R;
function boxNearPoint(box: RoadBox | undefined, mx: number, my: number) {
  return !box || (mx + CROWD_R >= box.minX && mx - CROWD_R <= box.maxX && my + CROWD_R >= box.minY && my - CROWD_R <= box.maxY);
}

function roadCrowding(mx: number, my: number, r: TrunkRoad) {
  if (!boxNearPoint(r.box, mx, my)) return 0;
  let pen = 0;
  for (let q = 1; q < r.pts.length; q++) {
    const d2 = distPtSegSq(mx, my, r.pts[q - 1], r.pts[q]);
    if (d2 < CROWD_R2) pen += (CROWD_R - Math.sqrt(d2)) * 5.0;
  }
  return pen;
}

export function crowdingPenalty(pts: number[][], roads: TrunkRoad[], hostRoad?: TrunkRoad) {
  let pen = 0;
  for (let p = 1; p < pts.length; p++) {
    const mx = (pts[p - 1][0] + pts[p][0]) * 0.5, my = (pts[p - 1][1] + pts[p][1]) * 0.5;
    for (let ri = 0; ri < roads.length; ri++) {
      if (roads[ri] !== hostRoad) pen += roadCrowding(mx, my, roads[ri]);
    }
  }
  return pen;
}

/** Pre-sample valid hall-range anchors once when a road joins the network; passing roads only need their box. */
export function indexRoad(net: SettlementNetwork, road: TrunkRoad, withAnchors = true) {
  road.box = polylineBox(road.pts);
  if (!withAnchors) return road;
  const anchors: Anchor[] = [];
  const minHallDist = net.center.r + GAP + 0.85;
  const minHall2 = minHallDist * minHallDist, maxR2 = net.maxRadius * net.maxRadius;
  eachSegment(road, ({ a, b, i, len, tx, ty, along }) => {
    const steps = Math.max(1, Math.round(len));
    for (let s = 0; s <= steps; s++) {
      const u = s / steps;
      const x = a[0] + (b[0] - a[0]) * u, y = a[1] + (b[1] - a[1]) * u;
      const dx = x - net.center.x, dy = y - net.center.y, d2 = dx * dx + dy * dy;
      if (d2 >= minHall2 && d2 <= maxR2) anchors.push({ road, segIdx: i - 1, x, y, tx, ty, distToHall: along + len * u });
    }
  });
  road.anchors = anchors;
  return road;
}

export function anchorLowerBound(a: Anchor, target: RoadPlot, maxDetour: number) {
  const minLen = Math.max(0, Math.hypot(a.x - target.x, a.y - target.y) - target.r - EXIT_PAD);
  if (minLen + a.distToHall > maxDetour) return Infinity;
  return minLen * 1.1 + a.distToHall * 0.14 - 0.9;
}

function segmentBox(a: number[], b: number[]): RoadBox {
  return {
    minX: Math.min(a[0], b[0]), maxX: Math.max(a[0], b[0]),
    minY: Math.min(a[1], b[1]), maxY: Math.max(a[1], b[1]),
  };
}

function bestCrossingOnRoad(a: number[], b: number[], road: TrunkRoad, current: { t: number; pt: number[]; road: TrunkRoad } | null) {
  let best = current;
  for (let q = 1; q < road.pts.length; q++) {
    if (!strictSegmentsCross(a, b, road.pts[q - 1], road.pts[q])) continue;
    const hit = crossingPoint(a, b, road.pts[q - 1], road.pts[q]);
    if (!best || hit.t > best.t) best = { ...hit, road };
  }
  return best;
}

/** Where `pts` last crosses a street already laid, as an anchor on that street, with the rest of `pts` from there. */
export function lastCrossing(net: SettlementNetwork, pts: number[][]) {
  for (let p = pts.length - 1; p >= 1; p--) {
    const a = pts[p - 1], b = pts[p];
    const segBox = segmentBox(a, b);
    let best: { t: number; pt: number[]; road: TrunkRoad } | null = null;
    for (const road of net.roads) {
      if (!road.box || boxesOverlap(segBox, road.box)) best = bestCrossingOnRoad(a, b, road, best);
    }
    if (best) {
      const { d: _d, ...anchor } = anchorNear(best.road, best.pt);
      return { anchor, pts: [[anchor.x, anchor.y], ...pts.slice(p)] };
    }
  }
  return null;
}

/**
 * Every point where street `pts` passes through `road`, a crossing through one of either's corners included, each once.
 * Where the street only starts or ends on the road, that is a junction, not a crossing.
 */
export function polylineCrossings(pts: number[][], road: number[][]) {
  const out: { pt: number[]; p: number }[] = [];
  const ends = [pts[0], pts[pts.length - 1]];
  for (let p = 1; p < pts.length; p++) {
    const a = pts[p - 1], b = pts[p];
    for (let q = 1; q < road.length; q++) {
      const c = road[q - 1], d = road[q];
      const den = (b[0] - a[0]) * (d[1] - c[1]) - (b[1] - a[1]) * (d[0] - c[0]);
      if (Math.abs(den) < 1e-9) continue;
      const t = ((c[0] - a[0]) * (d[1] - c[1]) - (c[1] - a[1]) * (d[0] - c[0])) / den;
      const u = ((c[0] - a[0]) * (b[1] - a[1]) - (c[1] - a[1]) * (b[0] - a[0])) / den;
      if (t < 0 || t >= 1 || u < 0 || u > 1) continue;
      const pt = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
      const seen = out.some(o => Math.hypot(o.pt[0] - pt[0], o.pt[1] - pt[1]) < 0.3);
      if (!seen && ends.every(e => Math.hypot(e[0] - pt[0], e[1] - pt[1]) > 0.06)) out.push({ pt, p });
    }
  }
  return out;
}
