import type { GraphEdge, RunExecution } from '../../generated/snapshot';
import type { Expedition } from '../../factory-types';
import type { FloorStation } from './model';
import { HALF_Y } from './zoom';

type Point = [number, number];
export interface Belt {
  from: string;
  to: string;
  points: Point[];
  loop: boolean;
  active: boolean;
}

export const beltKey = (edge: { from: string; to: string; loop?: boolean }) =>
  JSON.stringify([edge.from, edge.to, !!edge.loop]);

/** Returns run behind the stations, along the gantry's back rail. */
export const RETURN_RAIL = -HALF_Y + .2;

/** Forward belts leave east, turn halfway to the next column, and enter from the west. */
function forward(a: FloorStation, b: FloorStation): Point[] {
  if (a.y === b.y) return [];
  const mid = (a.x + b.x) / 2;
  return [[mid, a.y], [mid, b.y]];
}

/** A return leaves the verifier eastward, climbs to the back rail, runs west and
 * drops into the repaired station from its west side. */
function returnPath(a: FloorStation, b: FloorStation, step: number): Point[] {
  const out = a.x + step * .3, into = b.x - step * .3;
  return [[out, a.y], [out, RETURN_RAIL], [into, RETURN_RAIL], [into, b.y]];
}

/** Geometry for every declared edge. Activity is set per run by `markBelts`. */
export function routeBelts(stations: FloorStation[], edges: GraphEdge[], step: number) {
  const byName = new Map(stations.map(s => [s.name, s]));
  const belts: Belt[] = [];
  for (const edge of edges) {
    const a = byName.get(edge.from), b = byName.get(edge.to);
    if (!a || !b) continue;
    const loop = !!edge.loop;
    const points: Point[] = [[a.x, a.y], ...loop ? returnPath(a, b, step) : forward(a, b), [b.x, b.y]];
    belts.push({ from: edge.from, to: edge.to, loop, points, active: false });
  }
  return belts;
}

/** Light each belt that carries at least one run, then paint idle, forward and returns in that order. */
export function markBelts(belts: Belt[], active: Iterable<string>) {
  const keys = new Set(active);
  for (const belt of belts) belt.active = keys.has(beltKey(belt));
  return belts.sort((a, b) => Number(b.loop) - Number(a.loop) || Number(a.active) - Number(b.active));
}

function deliverySignal(signal: string | undefined, loop: boolean) {
  return loop ? ['ci_failed', 'conflict', 'repair_required'].includes(signal ?? '') : signal === 'ready';
}

function supportsEdge(source: RunExecution, kind: string, loop: boolean, current: RunExecution) {
  if (source.state !== 'completed' || source.outcome?.status === 'error') return false;
  if (source.endedAt != null && current.startedAt != null && source.endedAt > current.startedAt) return false;
  const signals = source.outcome?.signals;
  if (kind === 'verifier') return signals?.verdict === (loop ? 'rejected' : 'accepted');
  if (kind === 'delivery') return deliverySignal(signals?.delivery, loop);
  return !loop;
}

type Stations = Map<string, FloorStation>;

interface Visit {
  current: RunExecution;
  prior: RunExecution[];
}

/** Running executions of one run, each with the history of its own mapped item. */
function visitsOf(run: Expedition) {
  const result = new Map<string, Visit[]>();
  const details = run.runDetails!;
  if (!details.complete) return result;
  const paths = new Map<string, RunExecution[]>();
  for (const current of details.executions) {
    const key = (current.mapIndices ?? []).join(',');
    const prior = paths.get(key) ?? [];
    if (current.state === 'running') {
      if (!result.has(current.node)) result.set(current.node, []);
      result.get(current.node)!.push({ current, prior: prior.slice() });
    }
    prior.push(current);
    paths.set(key, prior);
  }
  return result;
}

/** A belt needs a handoff within one run and one mapped item. The same
 * destination may be revisited, or retried without leaving its instance. */
function handoff({ prior, current }: Visit, edge: GraphEdge, stations: Stations) {
  const previous = prior.findLastIndex(row => row.node === edge.to);
  const source = prior.findLastIndex(row => row.node === edge.from);
  if (source < 0 || source < previous) return false;
  if (edge.loop && (previous < 0 || prior[previous].instance === current.instance)) return false;
  const from = stations.get(edge.from)!;
  // A skipped branch from a previous iteration is not evidence for this join.
  if (!edge.loop && prior.slice(source + 1).some(v => (stations.get(v.node)?.stage ?? 0) < from.stage)) return false;
  return supportsEdge(prior[source], from.kind, !!edge.loop, current);
}

/** Edges this run has provably just crossed into one of its active stations. */
export function runEdges(run: Expedition, nodes: string[], edges: GraphEdge[], stations: Stations) {
  const visits = visitsOf(run);
  return edges.filter(edge => stations.has(edge.from) && nodes.includes(edge.to) &&
    (visits.get(edge.to) ?? []).some(visit => handoff(visit, edge, stations)));
}
