import { push, pop } from './min-heap';
import type { Circle, Position } from './layout/types';
import { GroundSpace, offset } from './ground-space';
import { filletCorner, GAP, smoothCorners } from './road-corners';

export { GAP };
export const EXIT_PAD = GAP + 0.12;
const directions = Array.from({ length: 8 }, (_, i) => {
  const x = Math.round(Math.cos(i * Math.PI / 4));
  const y = Math.round(Math.sin(i * Math.PI / 4));
  return { x, y, step: Math.hypot(x, y) };
});
const distance = (a: Position, b: Position) => Math.hypot(b.x - a.x, b.y - a.y);
const gridKey = (ix: number, iy: number) => (ix + 32768) * 65536 + (iy + 32768);
interface Step extends Position { ix: number; iy: number; cost: number; rank: number; parent?: Step }

export interface RoadPlot extends Circle { gated?: boolean }

function findSideExit(space: GroundSpace, plot: RoadPlot, heading: number, look: number, sign: 1 | -1) {
  const step = Math.PI / 12;
  for (let k = 1; k <= 5; k++) {
    const angle = heading + sign * k * step;
    const p = offset(plot, angle, plot.r + EXIT_PAD);
    if (!space.clear(p, GAP)) continue;
    if (look <= 0.6 || space.passable(p, offset(p, angle, look), GAP)) return p;
  }
  return null;
}

function lookaheadSpan(plot: RoadPlot, toward: Position, targetR: number) {
  const clearSpan = distance(plot, toward) - plot.r - targetR - 2 * EXIT_PAD;
  return clearSpan > 0.6 ? Math.min(4.2, clearSpan * 0.65) : 0;
}

function exitBlocked(space: GroundSpace, p: Position, angle: number, dev: number, look: number) {
  if (look <= 0.6 || dev > Math.PI / 3) return false;
  return !space.passable(p, offset(p, angle, look), GAP);
}

interface Door { p: Position; angle: number; score: number }

/** A walled town opens only at its four gates, nearest face first. */
function gateDoors(space: GroundSpace, plot: RoadPlot, heading: number): Door[] {
  const step = Math.PI / 2;
  const face = Math.round(heading / step) * step;
  const doors: Door[] = [];
  for (let i = 0; i < 4; i++) {
    const angle = face + Math.ceil(i / 2) * (i % 2 ? -1 : 1) * step;
    const p = offset(plot, angle, plot.r + EXIT_PAD);
    if (space.clear(p, GAP)) doors.push({ p, angle, score: i });
  }
  return doors;
}

/** Clear perimeter doors ranked by how directly they face `toward` and whether the way out is open. */
function rankedDoors(space: GroundSpace, plot: RoadPlot, toward: Position, targetR: number): Door[] {
  const heading = Math.atan2(toward.y - plot.y, toward.x - plot.x);
  if (plot.gated) return gateDoors(space, plot, heading);
  const look = lookaheadSpan(plot, toward, targetR);
  const doors: Door[] = [];
  const step = Math.PI / 12;
  for (let i = 0; i < 24; i++) {
    const dev = Math.ceil(i / 2) * step;
    const angle = heading + (i % 2 ? -dev : dev);
    const p = offset(plot, angle, plot.r + EXIT_PAD);
    if (!space.clear(p, GAP)) continue;
    const blocked = exitBlocked(space, p, angle, dev, look);
    // The door that faces the destination with an open way out always wins.
    const score = i === 0 && !blocked ? -1 : dev * 1.65 + (blocked ? 2.1 : 0);
    doors.push({ p, angle, score });
  }
  return doors.sort((a, b) => a.score - b.score);
}

/** Prefer an exit whose immediate forward corridor isn't blocked by an intervening plot. */
export function entrance(space: GroundSpace, plot: RoadPlot, toward: Position, targetR = 0) {
  // The door facing the destination outranks every other when it is clear, and for an open town when its way out is
  // too: skip ranking the rest. Street layout asks this for every candidate junction of every street.
  const heading = Math.atan2(toward.y - plot.y, toward.x - plot.x);
  const angle = plot.gated ? Math.round(heading / (Math.PI / 2)) * (Math.PI / 2) : heading;
  const facing = offset(plot, angle, plot.r + EXIT_PAD);
  if (space.clear(facing, GAP) && (plot.gated || !exitBlocked(space, facing, angle, 0, lookaheadSpan(plot, toward, targetR)))) return facing;
  return rankedDoors(space, plot, toward, targetR)[0]?.p ?? null;
}

/** The preferred door plus a few that face clearly different ways, for when the preferred one needs a detour. */
function doorOptions(space: GroundSpace, plot: RoadPlot, toward: Position, targetR: number, max = 3) {
  const picked: Door[] = [];
  for (const door of rankedDoors(space, plot, toward, targetR)) {
    if (picked.some(d => Math.abs(Math.atan2(Math.sin(d.angle - door.angle), Math.cos(d.angle - door.angle))) < 0.7)) continue;
    picked.push(door);
    if (picked.length >= max) break;
  }
  return picked.map(d => d.p);
}

function chainLength(pts: Position[]) {
  let len = 0;
  for (let i = 1; i < pts.length; i++) len += distance(pts[i - 1], pts[i]);
  return len;
}

function pruneForward(space: GroundSpace, raw: Position[]) {
  const out = [raw[0]];
  let i = 0;
  while (i < raw.length - 1) {
    let next = i + 1;
    for (let j = raw.length - 1; j > i + 1; j--) {
      if (space.passable(raw[i], raw[j], GAP)) { next = j; break; }
    }
    out.push(raw[next]);
    i = next;
  }
  return out;
}

function collapseMiddle(space: GroundSpace, pts: Position[]) {
  const out = pts.slice();
  let i = 1;
  while (i < out.length - 1) {
    if (space.passable(out[i - 1], out[i + 1], GAP)) out.splice(i, 1);
    else i++;
  }
  return out;
}

function shortcut(end: Position, node: Step, space: GroundSpace) {
  const raw: Position[] = [end];
  for (let it: Step | undefined = node; it; it = it.parent) raw.push({ x: it.x, y: it.y });
  raw.reverse();
  const fwd = collapseMiddle(space, pruneForward(space, raw));
  const bwd = collapseMiddle(space, pruneForward(space, raw.slice().reverse()).reverse());
  const pick = bwd.length < fwd.length || (bwd.length === fwd.length && chainLength(bwd) < chainLength(fwd)) ? bwd : fwd;
  return pick.map(p => [p.x, p.y]);
}

function expandStep(
  space: GroundSpace,
  p: Step,
  ctx: { start: Position; end: Position; maxCost: number; best: Map<number, number>; heap: Step[] },
) {
  const { start, end, maxCost, best, heap } = ctx;
  for (let i = 0; i < directions.length; i++) {
    const d = directions[i];
    const nix = p.ix + d.x, niy = p.iy + d.y;
    const key = gridKey(nix, niy);
    const cost = p.cost + d.step;
    if (cost >= (best.get(key) ?? Infinity)) continue;
    const next = { x: start.x + nix, y: start.y + niy };
    const rank = cost + distance(next, end);
    if (rank > maxCost || !space.passable(p, next, GAP)) continue;
    best.set(key, cost);
    push(heap, { x: next.x, y: next.y, ix: nix, iy: niy, cost, rank, parent: p });
  }
}

function detourRaw(space: GroundSpace, start: Position, end: Position, maxCost = Infinity) {
  const startDist = distance(start, end);
  if (startDist > maxCost) return [];
  const root: Step = { x: start.x, y: start.y, ix: 0, iy: 0, cost: 0, rank: startDist };
  const heap = [root];
  // Integer grid keys avoid allocating thousands of string keys per A* search.
  const best = new Map<number, number>([[gridKey(0, 0), 0]]);
  const budget = Math.min(7000, Math.ceil(root.rank * 42) + 450);
  const ctx = { start, end, maxCost, best, heap };
  while (heap.length && best.size < budget) {
    const p = pop(heap);
    if (p.rank > maxCost) return [];
    if (p.cost > best.get(gridKey(p.ix, p.iy))!) continue;
    if (space.passable(p, end, GAP)) return shortcut(end, p, space);
    expandStep(space, p, ctx);
  }
  return [];
}

/** Slide an ungated perimeter endpoint to face the first interior waypoint, removing doorstep kinks. */
function slidePerimeterEnd(space: GroundSpace, plot: RoadPlot, pts: number[][], atStart: boolean) {
  if (plot.gated || pts.length < 2) return pts;
  const targets = atStart
    ? (pts.length >= 3 ? [2, 1] : [1])
    : (pts.length >= 3 ? [pts.length - 3, pts.length - 2] : [pts.length - 2]);
  for (const idx of targets) {
    const target = { x: pts[idx][0], y: pts[idx][1] };
    const ang = Math.atan2(target.y - plot.y, target.x - plot.x);
    const cand = offset(plot, ang, plot.r + EXIT_PAD);
    if (!space.clear(cand, GAP) || !space.passable(cand, target, GAP)) continue;
    const pt = [cand.x, cand.y];
    return atStart ? [pt, ...pts.slice(idx)] : [...pts.slice(0, idx + 1), pt];
  }
  return pts;
}

function easedStreet(space: GroundSpace, start: Position, end: Position) {
  const dx = end.x - start.x, dy = end.y - start.y;
  const length = Math.hypot(dx, dy);
  const direct = [[start.x, start.y], [end.x, end.y]];
  if (length < 11) return direct;
  const bend = Math.sin(start.x * 0.7 + end.y * 0.7) * Math.min(0.6, length * 0.028) / length;
  const steps = Math.max(8, Math.min(18, Math.round(length * 0.85)));
  let last = start;
  const pts = [direct[0]];
  for (let i = 1; i <= steps; i++) {
    const u = i / steps, shift = Math.sin(Math.PI * u) * bend;
    const next = { x: start.x + u * dx - dy * shift, y: start.y + u * dy + dx * shift };
    if (!space.passable(last, next, GAP + 0.35)) return direct;
    pts.push([next.x, next.y]);
    last = next;
  }
  return pts;
}

/** Point and unit heading at fraction `u` of a polyline's length, walking from the far end when `reverse`. */
export function sampleRoad(pts: number[][], u: number, reverse = false) {
  const frac = reverse ? 1 - u : u;
  const clamped = Math.max(0, Math.min(1, frac));
  let total = 0;
  const segs: number[] = [];
  for (let i = 1; i < pts.length; i++) {
    const len = Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]);
    segs.push(len);
    total += len;
  }
  if (total <= 1e-6) return { x: pts[0][0], y: pts[0][1], dx: 1, dy: 0 };
  let target = clamped * total;
  for (let i = 0; i < segs.length; i++) {
    if (target <= segs[i] || i === segs.length - 1) {
      const t = segs[i] > 1e-6 ? target / segs[i] : 0;
      const a = pts[i];
      const b = pts[i + 1];
      const sign = reverse ? -1 : 1;
      const inv = segs[i] > 1e-6 ? sign / segs[i] : 1;
      return { x: a[0] + (b[0] - a[0]) * t, y: a[1] + (b[1] - a[1]) * t, dx: (b[0] - a[0]) * inv, dy: (b[1] - a[1]) * inv };
    }
    target -= segs[i];
  }
  const last = pts[pts.length - 1];
  return { x: last[0], y: last[1], dx: 1, dy: 0 };
}

export function polylineLength(pts: number[][]) {
  let len = 0;
  for (let i = 1; i < pts.length; i++) len += Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]);
  return len;
}

export function appendUniquePoint(out: number[][], pt: number[]) {
  const prev = out[out.length - 1];
  if (!prev || Math.hypot(pt[0] - prev[0], pt[1] - prev[1]) > 0.04) out.push(pt);
}

function connectDetour(space: GroundSpace, start: Position, end: Position, toPlot?: RoadPlot, maxCost = Infinity) {
  if (space.passable(start, end, GAP)) return [[start.x, start.y], [end.x, end.y]];
  const raw = detourRaw(space, start, end, maxCost);
  if (raw.length < 2) return [];
  return smoothCorners(space, toPlot ? slidePerimeterEnd(space, toPlot, raw, false) : raw);
}

export function connectPoints(space: GroundSpace, start: Position, end: Position) {
  return connectDetour(space, start, end);
}

/** Connect an existing road junction point to a destination plot with a clean perimeter arrival. */
export function connectPointToPlot(space: GroundSpace, start: Position, to: RoadPlot, maxCost = Infinity) {
  const end = entrance(space, to, start);
  return end ? connectDetour(space, start, end, to, maxCost) : [];
}

/** Clearance for a lane squeezed between neighbouring plots; streets keep the wider GAP. */
export const ALLEY_GAP = 0.3;

/** One straight lane from a road point to a plot boxed in by its neighbours, or null if it would clip a plot. */
export function alleyFrom(space: GroundSpace, start: Position, to: RoadPlot) {
  const end = offset(to, Math.atan2(start.y - to.y, start.x - to.x), to.r + ALLEY_GAP + 0.05);
  if (!space.clear(end, ALLEY_GAP) || !space.passable(start, end, ALLEY_GAP)) return null;
  return [[start.x, start.y], [end.x, end.y]];
}

/** Adjacent workshops share a short walk across their courtyard. */
export function courtyardPath(space: GroundSpace, hall: RoadPlot, district: Circle) {
  const gap = distance(hall, district) - hall.r - district.r;
  if (hall.gated || gap <= 0 || gap >= 2 * EXIT_PAD) return null;
  const heading = Math.atan2(district.y - hall.y, district.x - hall.x);
  const margin = gap * 0.4;
  const start = offset(hall, heading, hall.r + margin);
  const end = offset(district, heading + Math.PI, district.r + margin);
  return space.passable(start, end, margin - 1e-7) ? [[start.x, start.y], [end.x, end.y]] : null;
}

/** Total heading change along a route, so a hairpin smoothed into many small bends still counts as one. */
export function totalTurn(pts: number[][]) {
  let turn = 0;
  for (let i = 1; i < pts.length - 1; i++) {
    const a = Math.atan2(pts[i][1] - pts[i - 1][1], pts[i][0] - pts[i - 1][0]);
    const b = Math.atan2(pts[i + 1][1] - pts[i][1], pts[i + 1][0] - pts[i][0]);
    turn += Math.abs(Math.atan2(Math.sin(b - a), Math.cos(b - a)));
  }
  return turn;
}

function routeScore(pts: number[][], from: RoadPlot, to: RoadPlot) {
  let kink = 1.4 * Math.max(0, totalTurn(pts) - Math.PI / 4);
  const len = polylineLength(pts);
  const turnPen = (ax: number, ay: number, bx: number, by: number) => {
    const la = Math.hypot(ax, ay), lb = Math.hypot(bx, by);
    if (la < 1e-3 || lb < 1e-3) return 0;
    const cos = Math.max(-1, Math.min(1, (ax * bx + ay * by) / (la * lb)));
    return cos < 0.72 ? (0.72 - cos) * 9.0 : 0;
  };
  if (!from.gated && pts.length >= 2) {
    kink += turnPen(pts[0][0] - from.x, pts[0][1] - from.y, pts[1][0] - pts[0][0], pts[1][1] - pts[0][1]);
  }
  if (!to.gated && pts.length >= 2) {
    const a = pts[pts.length - 2], b = pts[pts.length - 1];
    kink += turnPen(b[0] - a[0], b[1] - a[1], to.x - b[0], to.y - b[1]);
  }
  for (let i = 1; i < pts.length - 1; i++) {
    kink += turnPen(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1], pts[i + 1][0] - pts[i][0], pts[i + 1][1] - pts[i][1]);
  }
  return len + kink;
}

interface RouteEnds { from: RoadPlot; to: RoadPlot; start: Position; end: Position; slideStart: boolean; maxCost?: number }

function buildRouteFrom(space: GroundSpace, ends: RouteEnds) {
  const { from, to, start, end, slideStart, maxCost = Infinity } = ends;
  if (space.passable(start, end, GAP)) {
    const direct = easedStreet(space, start, end);
    if (direct.length > 2 || !slideStart) return direct;
    return slidePerimeterEnd(space, to, slidePerimeterEnd(space, from, direct, true), false);
  }
  const raw = detourRaw(space, start, end, maxCost);
  if (raw.length < 2) return [];
  const alignedStart = slideStart ? slidePerimeterEnd(space, from, raw, true) : raw;
  return smoothCorners(space, slidePerimeterEnd(space, to, alignedStart, false));
}

function candidateStarts(space: GroundSpace, from: RoadPlot, to: RoadPlot, heading: number) {
  const look = lookaheadSpan(from, to, to.r);
  const starts: Position[] = [];
  for (const sign of [1, -1] as const) {
    const p = findSideExit(space, from, heading, look, sign);
    if (p) starts.push(p);
  }
  if (!starts.length) {
    const fallback = entrance(space, from, to, to.r);
    if (fallback) starts.push(fallback);
  }
  return starts;
}

function pickBestStartRoute(space: GroundSpace, from: RoadPlot, to: RoadPlot, end: Position, opts: { heading: number; maxCost: number }) {
  let best: number[][] = [];
  let bestScore = opts.maxCost;
  for (const start of candidateStarts(space, from, to, opts.heading)) {
    const pts = buildRouteFrom(space, { from, to, start, end, slideStart: true, maxCost: bestScore });
    if (pts.length < 2) continue;
    const sc = routeScore(pts, from, to);
    if (sc < bestScore) { bestScore = sc; best = pts; }
  }
  return best;
}

/** How far out a road lines up with a town gate, so it turns on open ground and runs straight through the gateway. */
const GATE_RUN = 4.5;

/**
 * The point in front of a gate where the road through it has already lined up, if that ground is open. The run stops
 * halfway to a place nearer than a full run, so the road turns towards it instead of passing it and doubling back.
 */
function gatePorch(space: GroundSpace, plot: RoadPlot, gate: Position, far: Position) {
  const angle = Math.atan2(gate.y - plot.y, gate.x - plot.x);
  const ahead = (far.x - plot.x) * Math.cos(angle) + (far.y - plot.y) * Math.sin(angle) - plot.r - EXIT_PAD;
  const run = Math.min(GATE_RUN, ahead / 2);
  if (run < 0.5) return null;
  const porch = offset(plot, angle, plot.r + EXIT_PAD + run);
  return space.clear(porch, GAP) && space.passable(gate, porch, GAP) ? porch : null;
}

/** Add the straight run through the gate to a route that ends (or starts) at its porch, rounding the turn onto it. */
function throughGate(space: GroundSpace, pts: number[][], gate: Position, atStart: boolean) {
  if (pts.length < 2) return pts;
  const joined = atStart ? [[gate.x, gate.y], ...pts] : [...pts, [gate.x, gate.y]];
  const i = atStart ? 1 : joined.length - 2;
  return [...joined.slice(0, i), ...filletCorner(space, joined[i - 1], joined[i], joined[i + 1]), ...joined.slice(i + 1)];
}

function routeToDoor(space: GroundSpace, from: RoadPlot, to: RoadPlot, end: Position, opts: { bay?: Position; maxCost: number }) {
  if (opts.bay) return buildRouteFrom(space, { from, to, start: opts.bay, end, slideStart: false, maxCost: opts.maxCost });
  if (from.gated) {
    const gate = entrance(space, from, to, to.r);
    const porch = gate && gatePorch(space, from, gate, end);
    if (!gate) return [];
    const pts = buildRouteFrom(space, { from, to, start: porch ?? gate, end, slideStart: true, maxCost: opts.maxCost });
    return porch ? throughGate(space, pts, gate, true) : pts;
  }
  const heading = Math.atan2(to.y - from.y, to.x - from.x);
  const directStart = offset(from, heading, from.r + EXIT_PAD);
  if (space.clear(directStart, GAP) && space.passable(directStart, end, GAP)) {
    return easedStreet(space, directStart, end);
  }
  return pickBestStartRoute(space, from, to, end, { heading, maxCost: opts.maxCost });
}

function routeThroughDoor(space: GroundSpace, from: RoadPlot, to: RoadPlot, end: Position, opts: { bay?: Position; maxCost: number }) {
  const porch = to.gated ? gatePorch(space, to, end, from) : null;
  return porch ? throughGate(space, routeToDoor(space, from, to, porch, opts), end, false) : routeToDoor(space, from, to, end, opts);
}

/**
 * Join accessible edges. A sealed plot has no through-road or traffic. When the door facing the source needs a
 * detour, other doors are tried too, so a road never hairpins around a house to reach the nearest-looking one.
 */
export function groundRoute(space: GroundSpace, from: RoadPlot, to: RoadPlot, bay?: Position, maxCost = Infinity) {
  // Fast path: if the direct facing door already produces a nearly straight route, skip ranking all 24 angles.
  const first = entrance(space, to, from, from.r);
  if (first) {
    const pts = routeThroughDoor(space, from, to, first, { bay, maxCost });
    if (pts.length >= 2 && totalTurn(pts) < 0.35) return pts;
  }
  let best: number[][] = [];
  let bestScore = maxCost;
  for (const end of doorOptions(space, to, from, from.r)) {
    const pts = routeThroughDoor(space, from, to, end, { bay, maxCost: bestScore });
    if (pts.length < 2) continue;
    const score = routeScore(pts, from, to);
    if (score < bestScore) { bestScore = score; best = pts; }
    if (!best.length || totalTurn(best) < 0.35) break;
  }
  return best;
}
