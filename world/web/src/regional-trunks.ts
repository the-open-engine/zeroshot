/** Merge regional highways that approach the same town side by side into one shared trunk with a Y junction. */
import type { RepoRoad, RoadJoin } from './world-types.js';
import type { Compound } from './world-types.js';
import { appendUniquePoint, polylineLength, sampleRoad } from './ground-route.js';

/** Centre lines this close read as one road with a seam, or two roads with a sliver of grass between. */
const MERGE_R = 1.7;
/** Roads that only meet at the gate keep their own approach. */
const MIN_SHARED = 1.5;
/** Each road keeps at least this much of its own surface before it joins a trunk. */
const MIN_OWN = 1.0;
const STEP = 0.25;

interface Sample { x: number; y: number; s: number }
interface Projection { s: number; d: number }

function resample(pts: number[][]): Sample[] {
  const out: Sample[] = [{ x: pts[0][0], y: pts[0][1], s: 0 }];
  let s = 0;
  for (let i = 1; i < pts.length; i++) {
    const [ax, ay] = pts[i - 1];
    const [bx, by] = pts[i];
    const len = Math.hypot(bx - ax, by - ay);
    const n = Math.max(1, Math.ceil(len / STEP));
    for (let k = 1; k <= n; k++) out.push({ x: ax + (bx - ax) * k / n, y: ay + (by - ay) * k / n, s: s + len * k / n });
    s += len;
  }
  return out;
}

/** Arc position of the closest point on a polyline, and its distance. */
function project(pts: number[][], x: number, y: number): Projection {
  let best: Projection = { s: 0, d: Infinity };
  let along = 0;
  for (let i = 1; i < pts.length; i++) {
    const [ax, ay] = pts[i - 1];
    const dx = pts[i][0] - ax, dy = pts[i][1] - ay;
    const len2 = dx * dx + dy * dy;
    const len = Math.sqrt(len2);
    const u = len2 > 1e-9 ? Math.max(0, Math.min(1, ((x - ax) * dx + (y - ay) * dy) / len2)) : 0;
    const d = Math.hypot(x - ax - dx * u, y - ay - dy * u);
    if (d < best.d) best = { s: along + len * u, d };
    along += len;
  }
  return best;
}

function pointAt(pts: number[][], s: number) {
  const { x, y } = sampleRoad(pts, s / (polylineLength(pts) || 1));
  return [x, y];
}

/** The part of a polyline from arc position `from` to `to`. */
function slice(pts: number[][], from: number, to: number) {
  const out: number[][] = [];
  appendUniquePoint(out, pointAt(pts, from));
  let along = 0;
  for (let i = 1; i < pts.length; i++) {
    along += Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]);
    if (along > from && along < to) appendUniquePoint(out, pts[i]);
  }
  appendUniquePoint(out, pointAt(pts, to));
  return out;
}

interface Join { own: number[][]; trunk: number[][]; join: RoadJoin }

/**
 * `own` ends at `town`; `host` is oriented to end at the same town. Cut `own` where it enters the host's corridor and
 * hand it over to the host with a gentle Y, so the shared stretch is one road.
 */
function joinAtEnd(own: number[][], hostRoad: RepoRoad, host: number[][]): Join | null {
  if (own.length < 2 || host.length < 2) return null;
  const samples = resample(own);
  const total = samples[samples.length - 1].s;
  let first = samples.length;
  for (let i = samples.length - 1; i >= 0; i--) {
    if (project(host, samples[i].x, samples[i].y).d >= MERGE_R) break;
    first = i;
  }
  if (first >= samples.length) return null;
  const cut = samples[first];
  if (total - cut.s < MIN_SHARED || cut.s < MIN_OWN) return null;
  const hostLen = polylineLength(host);
  const proj = project(host, cut.x, cut.y);
  // The run has to lie along the host: roads meeting head-on or square at a gate are a crossing, not a trunk.
  if (hostLen - proj.s < MIN_SHARED) return null;
  const lead = Math.max(0.8, Math.min(2.4, proj.d * 1.4));
  const at = Math.min(hostLen - 0.4, proj.s + lead);
  if (at <= 0) return null;
  const j = pointAt(host, at);
  const mine = slice(own, 0, cut.s);
  appendUniquePoint(mine, j);
  return { own: mine, trunk: slice(host, at, hostLen), join: { x: j[0], y: j[1], host: hostRoad.id } };
}

const reversed = (pts: number[][]) => pts.slice().reverse();
const touches = (road: RepoRoad, town: Compound) => road.fromComp === town || road.toComp === town;
/** The host's logical route oriented to finish at `town`. */
const towardTown = (host: RepoRoad, town: Compound) => (host.toComp === town ? host.pts : reversed(host.pts));

function concat(...parts: number[][][]) {
  const out: number[][] = [];
  for (const part of parts) for (const pt of part) appendUniquePoint(out, pt);
  return out;
}

/**
 * Highways are laid strongest first. A later highway that runs into an earlier one's corridor on the way to their
 * shared town joins it instead of running beside it. `pts` stays the full route that traffic follows; `ownPts` is the
 * surface this road adds to the map.
 */
export function shareRegionalTrunks(roads: RepoRoad[]) {
  const laid: RepoRoad[] = [];
  for (const road of roads) {
    if (!road.onGround || road.pts.length < 2) continue;
    const to = firstJoin(road, laid, road.toComp, road.pts);
    const from = firstJoin(road, laid, road.fromComp, reversed(to?.own ?? road.pts));
    if (to || from) {
      const own = from ? reversed(from.own) : to!.own;
      road.joins = { from: from?.join, to: to?.join };
      road.ownPts = own;
      road.pts = concat(from ? reversed(from.trunk) : [], own, to?.trunk ?? []);
    }
    laid.push(road);
  }
}

/** The first earlier highway into `town` that `own` (oriented to end there) runs into, recorded on the host. */
function firstJoin(road: RepoRoad, laid: RepoRoad[], town: Compound, own: number[][]) {
  for (const host of laid) {
    if (!touches(host, town)) continue;
    const hit = joinAtEnd(own, host, towardTown(host, town));
    if (!hit) continue;
    (host.carries ??= []).push(road.id);
    return hit;
  }
  return null;
}
