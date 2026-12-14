/** Pure hierarchical settlement street tree: regional arteries first, collector trunks, then short T-branches. */
import type { District, Position } from './layout/types';
import type { GroundSpace } from './ground-space';
import { distPtSeg } from './math';
import { ALLEY_GAP, alleyFrom, appendUniquePoint, courtyardPath, entrance, EXIT_PAD, GAP, polylineLength, type RoadPlot } from './ground-route';
import { offset } from './ground-space';
import { anchorLowerBound, anchorNear, countCrossings, crowdingPenalty, indexRoad, lastCrossing, leaveHost, polylineCrossings, type RoadBox } from './street-branches';

export interface RoadJunction {
  x: number;
  y: number;
  tx: number;
  ty: number;
  bx: number;
  by: number;
  hostW: number;
  branchW: number;
  branchLen: number;
  grade: number;
  onStone?: boolean;
}

export interface TrunkRoad {
  pts: number[][];
  fromHall: boolean;
  baseDist: number;
  grade: number;
  regional?: boolean;
  onStone?: boolean;
  /** Its first point is the hall door, there only so later streets see the stretch drawn from it. */
  doorFirst?: boolean;
  parent?: { road: TrunkRoad; segIdx: number; junction: number[] };
  district?: District;
  box?: RoadBox;
  anchors?: Anchor[];
}

export interface Anchor {
  road: TrunkRoad;
  segIdx: number;
  x: number;
  y: number;
  tx: number;
  ty: number;
  distToHall: number;
}

export interface SettlementNetwork {
  space: GroundSpace;
  center: RoadPlot;
  maxRadius: number;
  roads: TrunkRoad[];
  /** Highways near the town that are not its own trunks: streets cross them at a crossroads but never branch off them. */
  others: TrunkRoad[];
  /** Where a street leaving the hall is drawn from, so streets laid later see that stretch too. */
  door?: (pt: number[]) => number[];
  hubAngles: number[];
  junctions: (RoadJunction & { road: TrunkRoad; branch?: TrunkRoad })[];
}

export interface ConnectResult {
  pts: number[][];
  fullPts: number[][];
  branched: boolean;
}

export interface ConnectOptions {
  allowCourtyard?: boolean;
  addToNetwork?: boolean;
  district?: District;
  routeDirect: (a: RoadPlot, b: RoadPlot, maxCost?: number) => number[][];
  routeFromPoint: (p: Position, b: RoadPlot, maxCost?: number) => number[][];
}

function angleDiff(a: number, b: number) {
  return Math.abs(Math.atan2(Math.sin(a - b), Math.cos(a - b)));
}

function hubCongestionPenalty(exitAngle: number, hubAngles: number[], gated: boolean) {
  let minGap = Math.PI;
  for (const a of hubAngles) minGap = Math.min(minGap, angleDiff(exitAngle, a));
  if (gated) return minGap < 0.35 ? 14.0 : 0;
  let pen = minGap < 0.58 ? 11.5 : minGap < 0.80 ? 4.8 : 0;
  if (hubAngles.length >= 5) pen += (hubAngles.length - 4) * 2.5;
  return pen;
}

function clipOutward(pts: number[][], center: Position, maxRadius: number) {
  const out: number[][] = [];
  for (let i = 0; i < pts.length; i++) {
    out.push(pts[i]);
    if (i > 0 && Math.hypot(pts[i][0] - center.x, pts[i][1] - center.y) > maxRadius) break;
  }
  return out;
}

export function createSettlementNetwork(space: GroundSpace, center: RoadPlot, maxRadius: number, door?: (pt: number[]) => number[]): SettlementNetwork {
  return { space, center, maxRadius, roads: [], others: [], door, hubAngles: [], junctions: [] };
}

/** A street from the hall as it is drawn: from the door, not from where the router started it. */
function fromDoor(net: SettlementNetwork, pts: number[][]) {
  if (!net.door || pts.length < 2) return pts;
  const out = [net.door(pts[0])];
  for (const pt of pts) appendUniquePoint(out, pt);
  return out;
}

/** Lay a street from the hall with its door stretch, still measuring distance along it from where it was routed. */
function withDoor(net: SettlementNetwork, node: TrunkRoad) {
  const pts = fromDoor(net, node.pts);
  node.baseDist -= polylineLength(pts) - polylineLength(node.pts);
  node.doorFirst = pts.length > node.pts.length;
  node.pts = pts;
  return node;
}

export function seedRegionalTrunk(net: SettlementNetwork, pts: number[][], reverse: boolean, grade = 1, onStone = false) {
  if (pts.length < 2) return;
  const oriented = reverse ? pts.slice().reverse() : pts;
  const local = clipOutward(oriented, net.center, net.maxRadius);
  if (local.length < 2) return;
  net.roads.push(indexRoad(net, withDoor(net, { pts: local, fromHall: true, baseDist: 0, grade, regional: true, onStone })));
  net.hubAngles.push(Math.atan2(local[0][1] - net.center.y, local[0][0] - net.center.x));
}

/** A highway that passes the town, or leaves it on another's trunk: each stretch of it within reach of the streets. */
export function seedPassingRoad(net: SettlementNetwork, pts: number[][], grade = 1, onStone = false) {
  let run: number[][] = [];
  const flush = () => {
    if (run.length >= 2) net.others.push(indexRoad(net, { pts: run, fromHall: false, baseDist: 0, grade, regional: true, onStone }, false));
    run = [];
  };
  for (let i = 1; i < pts.length; i++) {
    const a = pts[i - 1], b = pts[i];
    if (distPtSeg(net.center.x, net.center.y, [a[0], a[1], b[0], b[1]]) > net.maxRadius) { flush(); continue; }
    if (!run.length) run.push(a);
    run.push(b);
  }
  flush();
}

function pickCandidateAnchors(net: SettlementNetwork, target: RoadPlot) {
  const minTargetDist = target.r + GAP + 0.15;
  const minTarget2 = minTargetDist * minTargetDist;
  const all: { a: Anchor; d2: number }[] = [];
  const perRoadEntries: { a: Anchor; d2: number }[] = [];
  for (let ri = 0; ri < net.roads.length; ri++) {
    const anchors = net.roads[ri].anchors;
    if (!anchors) continue;
    let best: { a: Anchor; d2: number } | null = null;
    for (let i = 0; i < anchors.length; i++) {
      const a = anchors[i];
      const dx = a.x - target.x, dy = a.y - target.y, d2 = dx * dx + dy * dy;
      if (d2 <= minTarget2) continue;
      const entry = { a, d2 };
      all.push(entry);
      if (!best || d2 < best.d2) best = entry;
    }
    if (best) perRoadEntries.push(best);
  }
  all.sort((x, y) => x.d2 - y.d2);
  perRoadEntries.sort((x, y) => x.d2 - y.d2);
  const perRoad = perRoadEntries.map(x => x.a);
  const picked = all.slice(0, 22).map(x => x.a);
  const seen = new Set(picked);
  for (const a of perRoad) if (!seen.has(a)) picked.push(a);
  return { picked, perRoad };
}

function junctionAnglePenalty(pts: number[][], anchor: Anchor) {
  const dx = pts[1][0] - pts[0][0], dy = pts[1][1] - pts[0][1];
  const len = Math.hypot(dx, dy) || 1;
  const align = Math.abs((dx / len) * anchor.tx + (dy / len) * anchor.ty);
  return align > 0.5 ? (align - 0.5) * 6.5 : 0;
}

function departureKinkPenalty(center: RoadPlot, pts: number[][]) {
  if (center.gated || pts.length < 2) return 0;
  const rx = pts[0][0] - center.x, ry = pts[0][1] - center.y;
  const dx = pts[1][0] - pts[0][0], dy = pts[1][1] - pts[0][1];
  const lr = Math.hypot(rx, ry), ld = Math.hypot(dx, dy);
  if (lr < 1e-3 || ld < 1e-3) return 0;
  const cos = Math.max(-1, Math.min(1, (rx * dx + ry * dy) / (lr * ld)));
  return cos < 0.72 ? (0.72 - cos) * 14.0 : 0;
}

function junctionSpacingPenalty(net: SettlementNetwork, anchor: Anchor) {
  let pen = 0;
  for (const j of net.junctions) {
    if (j.road !== anchor.road) continue;
    const d = Math.hypot(anchor.x - j.x, anchor.y - j.y);
    if (d <= 0.45) pen -= 0.9;
    else if (d < 2.1) pen += 2.2;
  }
  return pen;
}

function maxBranchDetour(net: SettlementNetwork, target: RoadPlot) {
  const span = Math.max(1.0, Math.hypot(target.x - net.center.x, target.y - net.center.y) - net.center.r - target.r);
  return Math.max(span * 1.75, span + 6.5);
}

function scoreBranch(net: SettlementNetwork, anchor: Anchor, pts: number[][], maxDetour: number) {
  const len = polylineLength(pts);
  if (len + anchor.distToHall > maxDetour) return Infinity;
  const crosses = countCrossings(pts, net.roads, { road: anchor.road, segIdx: anchor.segIdx }) + countCrossings(pts, net.others);
  const crowd = crowdingPenalty(pts, net.roads, anchor.road);
  return len * 1.1
    + anchor.distToHall * 0.14
    + junctionAnglePenalty(pts, anchor)
    + junctionSpacingPenalty(net, anchor)
    + crosses * 28
    + crowd;
}

interface ScoredBranch { anchor: Anchor; pts: number[][]; score: number }

function bestStraightBranch(net: SettlementNetwork, target: RoadPlot, picked: Anchor[], maxDetour: number) {
  let best: ScoredBranch | null = null;
  for (const a of picked) {
    if (anchorLowerBound(a, target, maxDetour) >= (best?.score ?? Infinity)) continue;
    const end = entrance(net.space, target, a);
    if (!end || !net.space.passable(a, end, GAP)) continue;
    const pts = [[a.x, a.y], [end.x, end.y]];
    const score = scoreBranch(net, a, pts, maxDetour);
    if (score < (best?.score ?? Infinity)) best = { anchor: a, pts, score };
  }
  return best;
}

function findBestBranch(net: SettlementNetwork, target: RoadPlot, routeFromPoint: ConnectOptions['routeFromPoint']) {
  const maxDetour = maxBranchDetour(net, target);
  const { picked, perRoad } = pickCandidateAnchors(net, target);
  let best = bestStraightBranch(net, target, picked, maxDetour);
  if (best && best.score < 22) return best;
  for (const a of perRoad.slice(0, 5)) {
    const bestScore = best?.score ?? Infinity;
    if (anchorLowerBound(a, target, maxDetour) >= bestScore) continue;
    const maxLen = Math.min(maxDetour - a.distToHall, (bestScore + 0.9 - a.distToHall * 0.14) / 1.1);
    const routed = routeFromPoint(a, target, maxLen);
    if (routed.length < 2) continue;
    const { anchor, pts } = leaveHost(net, a, routed);
    const score = scoreBranch(net, anchor, pts, maxDetour);
    if (score < bestScore) best = { anchor, pts, score };
  }
  return best;
}

/** Reconstruct the full centerline path from Town Hall perimeter through any parent trunks to the destination. */
export function traceFromHall(node: TrunkRoad): number[][] {
  const out: number[][] = [];
  const appendTrunk = (road: TrunkRoad, stopSegIdx?: number, stopPt?: number[]) => {
    if (road.parent) appendTrunk(road.parent.road, road.parent.segIdx, road.parent.junction);
    const limit = stopSegIdx == null ? road.pts.length - 1 : Math.min(stopSegIdx, road.pts.length - 1);
    for (let i = road.doorFirst ? 1 : 0; i <= limit; i++) appendUniquePoint(out, road.pts[i]);
    if (stopPt) appendUniquePoint(out, stopPt);
  };
  appendTrunk(node);
  return out;
}

function propagateGrade(node: TrunkRoad, grade: number) {
  for (let cur = node.parent?.road; cur; cur = cur.parent?.road) {
    if (cur.district && cur.district.roadGrade < grade) cur.district.roadGrade = grade;
  }
}

function registerRoad(net: SettlementNetwork, node: TrunkRoad, add: boolean) {
  if (!add) return;
  if (node.fromHall && node.pts.length >= 2) {
    net.hubAngles.push(Math.atan2(node.pts[0][1] - net.center.y, node.pts[0][0] - net.center.x));
    withDoor(net, node);
  }
  net.roads.push(indexRoad(net, node));
}

function scoreDirect(net: SettlementNetwork, direct: number[][]) {
  if (direct.length < 2) return Infinity;
  const exitAngle = Math.atan2(direct[0][1] - net.center.y, direct[0][0] - net.center.x);
  return polylineLength(direct)
    + hubCongestionPenalty(exitAngle, net.hubAngles, Boolean(net.center.gated))
    + departureKinkPenalty(net.center, direct)
    + (countCrossings(direct, net.roads) + countCrossings(fromDoor(net, direct), net.others)) * 28
    + crowdingPenalty(direct, net.roads);
}

/** The grade a street is drawn at: a quarter's street is promoted when a busier quarter branches off further out. */
function drawnGrade(road: TrunkRoad) {
  return road.district?.roadGrade ?? road.grade;
}

function trunkHalfWidth(road: TrunkRoad) {
  if (road.regional) return road.grade >= 1 ? 0.52 : 0.46;
  const g = drawnGrade(road);
  return g >= 2 ? 0.28 : g === 1 ? 0.22 : 0.15;
}

function recordJunction(net: SettlementNetwork, anchor: Anchor, pts: number[][], branchGrade: number, branch?: TrunkRoad) {
  if (pts.length < 2) return;
  const dx = pts[1][0] - pts[0][0], dy = pts[1][1] - pts[0][1];
  const segLen = Math.hypot(dx, dy);
  if (segLen < 1e-4) return;
  const branchW = branchGrade >= 2 ? 0.28 : branchGrade === 1 ? 0.22 : 0.15;
  net.junctions.push({
    x: anchor.x, y: anchor.y, tx: anchor.tx, ty: anchor.ty,
    bx: dx / segLen, by: dy / segLen,
    hostW: trunkHalfWidth(anchor.road), branchW, branchLen: segLen,
    grade: Math.max(anchor.road.grade, branchGrade),
    onStone: anchor.road.onStone, road: anchor.road, branch,
  });
}

/** Junction pads take the width and paving both streets end up with, not what they had when they met. */
export function exportedJunctions(net: SettlementNetwork): RoadJunction[] {
  return net.junctions.map(({ road, branch, ...j }) => ({
    ...j,
    hostW: trunkHalfWidth(road),
    branchW: branch ? trunkHalfWidth(branch) : j.branchW,
    grade: Math.max(road.regional ? road.grade : drawnGrade(road), branch ? drawnGrade(branch) : j.grade),
  }));
}

/** A road several times longer than the gap it spans is a detour around crowded plots, not a street. */
function isDetour(net: SettlementNetwork, target: RoadPlot, pts: number[][]) {
  if (pts.length < 2) return true;
  const gap = Math.max(1, Math.hypot(target.x - net.center.x, target.y - net.center.y) - net.center.r - target.r);
  return polylineLength(pts) > Math.max(gap * 2.2, gap + 5);
}

interface Alley { anchor: Anchor | null; pts: number[][] }

/** The shortest straight alley from the hall or an existing street that crosses no other road. */
function bestAlley(net: SettlementNetwork, target: RoadPlot): Alley | null {
  let best: Alley | null = null;
  let bestLen = Infinity;
  const consider = (start: Position | null, anchor: Anchor | null) => {
    const pts = start && alleyFrom(net.space, start, target);
    if (!pts) return;
    const host = anchor ? { road: anchor.road, segIdx: anchor.segIdx } : undefined;
    if (countCrossings(pts, net.roads, host) || countCrossings(pts, net.others)) return;
    const len = polylineLength(pts);
    if (len < bestLen) { bestLen = len; best = { anchor, pts }; }
  };
  const heading = Math.atan2(target.y - net.center.y, target.x - net.center.x);
  consider(entrance(net.space, net.center, target), null);
  if (!net.center.gated) {
    for (let k = 0; k <= 8; k++) {
      const dev = Math.ceil(k / 2) * (Math.PI / 12) * (k % 2 ? -1 : 1);
      consider(offset(net.center, heading + dev, net.center.r + ALLEY_GAP + 0.1), null);
    }
  }
  for (const a of pickCandidateAnchors(net, target).picked) consider(a, a);
  return best;
}

function attachBranch(net: SettlementNetwork, anchor: Anchor, pts: number[][], opts: ConnectOptions, add: boolean): ConnectResult {
  const grade = opts.district?.roadGrade ?? 0;
  const node: TrunkRoad = {
    pts, fromHall: false, baseDist: anchor.distToHall, grade,
    parent: { road: anchor.road, segIdx: anchor.segIdx, junction: [anchor.x, anchor.y] },
    district: opts.district,
  };
  registerRoad(net, node, add);
  if (opts.district) propagateGrade(node, opts.district.roadGrade);
  recordJunction(net, anchor, pts, grade, node);
  return { pts, fullPts: traceFromHall(node), branched: true };
}

function attachDirect(net: SettlementNetwork, pts: number[][], opts: ConnectOptions, add: boolean): ConnectResult {
  if (pts.length < 2) return { pts: [], fullPts: [], branched: false };
  registerRoad(net, { pts, fromHall: true, baseDist: 0, grade: opts.district?.roadGrade ?? 0, district: opts.district }, add);
  return { pts, fullPts: pts, branched: false };
}

/** A boxed-in plot gets a short alley between its neighbours instead of a lap around the village. */
function alleyInstead(net: SettlementNetwork, target: RoadPlot, pts: number[][]) {
  if (!isDetour(net, target, pts)) return null;
  const alley = bestAlley(net, target);
  return alley && (pts.length < 2 || polylineLength(alley.pts) < polylineLength(pts) * 0.6) ? alley : null;
}

/** Where a street has to cross a highway that is not one of the town's own trunks, the two meet at a crossroads. */
function markCrossroads(net: SettlementNetwork, pts: number[][], grade: number) {
  for (const road of net.others) {
    for (const { pt, p } of polylineCrossings(pts, road.pts)) {
      const { d: _d, ...anchor } = anchorNear(road, pt);
      recordJunction(net, anchor, [pt, pts[p]], grade);
      recordJunction(net, anchor, [pt, pts[p - 1]], grade);
    }
  }
}

/** A street that would cross one already laid starts from it instead, so streets meet at junctions and never cross. */
function attach(net: SettlementNetwork, anchor: Anchor | null, pts: number[][], opts: ConnectOptions, add: boolean) {
  const crossed = pts.length >= 2 ? lastCrossing(net, pts) : null;
  const res = crossed ? attachBranch(net, crossed.anchor, crossed.pts, opts, add)
    : anchor ? attachBranch(net, anchor, pts, opts, add) : attachDirect(net, pts, opts, add);
  markCrossroads(net, res.branched ? res.pts : fromDoor(net, res.pts), opts.district?.roadGrade ?? 0);
  return res;
}

function directLowerBound(net: SettlementNetwork, target: RoadPlot) {
  const span = Math.max(0, Math.hypot(target.x - net.center.x, target.y - net.center.y) - net.center.r - target.r - 2 * EXIT_PAD);
  const hubPen = !net.center.gated && net.hubAngles.length >= 5 ? (net.hubAngles.length - 4) * 2.5 : 0;
  return span + hubPen;
}

function branchBeatsDirect(net: SettlementNetwork, target: RoadPlot, branch: ScoredBranch | null) {
  return Boolean(branch && branch.score < directLowerBound(net, target) && !isDetour(net, target, branch.pts));
}

export function connectDestination(net: SettlementNetwork, target: RoadPlot, opts: ConnectOptions): ConnectResult {
  const add = opts.addToNetwork !== false;
  const walk = opts.allowCourtyard ? courtyardPath(net.space, net.center, target) : null;
  if (walk) return attachDirect(net, walk, opts, add);
  const branch = findBestBranch(net, target, opts.routeFromPoint);
  if (branchBeatsDirect(net, target, branch)) return attach(net, branch!.anchor, branch!.pts, opts, add);
  const direct = opts.routeDirect(net.center, target, branch ? branch.score : Infinity);
  const useBranch = Boolean(branch && branch.score <= scoreDirect(net, direct));
  const alley = alleyInstead(net, target, useBranch ? branch!.pts : direct);
  if (alley) return attach(net, alley.anchor, alley.pts, opts, add);
  return useBranch ? attach(net, branch!.anchor, branch!.pts, opts, add) : attach(net, null, direct, opts, add);
}
