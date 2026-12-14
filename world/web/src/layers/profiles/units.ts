/** One courtyard unit per active run: its stage column, its own verdicts and its packed position. */
import type { GraphEdge, RunDetails, RunExecution } from '../../generated/snapshot';
import type { Expedition } from '../../factory-types';
import { attention } from '../../host/status';
import { runMood, type RunEvidence, type RunMood } from '../../hud/run-live/run-story';
import type { StageSummary } from '../../zeroshot-stages';
import type { FloorStation } from './model';
import { beltKey, runEdges } from './routes';
import { HALF_Y } from './zoom';

export type RunStatus = RunMood;
export type PipState = 'idle' | 'active' | 'accepted' | 'rejected';

export interface RunUnit {
  run: Expedition;
  /** The stage column the unit stands under: its earliest active stage. */
  col: number;
  /** Active stations. Parallel reviewers share one unit. */
  nodes: string[];
  status: RunStatus;
  notice: string;
  /** Stations whose verdict sent this run back, and the stations it returned to. */
  rejected: string[];
  repairing: string[];
  accepted: string[];
  /** Belt keys this run has just crossed. */
  edges: string[];
  /** One cue per station in the unit's column, west-to-east order of the gantry rows. */
  pips: PipState[];
  x: number;
  y: number;
}

export interface Courtyard {
  top: number;
  bottom: number;
  /** Spacing between unit centers; units shrink with it so a crowded bay never overflows. */
  pitch: number;
  /** Units back to front, so frames paint without sorting. */
  order: RunUnit[];
}

const MAX_PITCH = .44, MIN_PITCH = .14;

/** A unit's own verdicts are stricter than run-wide history: a rejection counts once its loop belt is crossed. */
export function unitEvidence(unit: RunUnit): RunEvidence {
  return { mood: unit.status, nodes: unit.nodes, rejected: unit.rejected, accepted: unit.accepted };
}

/** Draw scale of a run unit: a courtyard at full pitch draws units full size. */
export const unitSize = (item: { courtyard: Courtyard }) => item.courtyard.pitch / MAX_PITCH;

/** What a skin needs to paint one courtyard unit or outdoor Field Wagon. */
export type WagonUnit = Pick<RunUnit, 'run' | 'status'>;

const FAILED = new Set(['failed', 'failing', 'error']);

/** A Field Wagon (a run no configured profile owns) takes the same four moods as a courtyard
 * unit. Waiting for you wins; a failed or quietly stalled run is stalled. */
export function fieldWagonStatus(e: Expedition, summary: Pick<StageSummary, 'repairing' | 'isQuiet'>): RunStatus {
  const status = runMood(e, false, summary.repairing);
  if (status === 'awaiting' || status === 'stalled') return status;
  const failed = [e.state, e.outcome, e.runDetails?.result?.status].some(s => FAILED.has(s ?? ''));
  return failed || summary.isQuiet ? 'stalled' : status;
}

// A station can display a single verdict only for one unambiguous job. Keep
// concurrent or mapped reviews neutral instead of borrowing another verdict.
function acceptedReview(row?: RunExecution) {
  return row?.state === 'completed' && !row.mapIndices?.length &&
    row.outcome?.status !== 'error' && row.outcome?.signals?.verdict === 'accepted';
}

function acceptedBy(run: Expedition, stations: FloorStation[], skip: Set<string>) {
  const details = run.runDetails!;
  if (!details.complete) return [];
  const latest = new Map(details.executions.map(row => [row.node, row]));
  return stations.filter(s => s.kind === 'verifier' && !skip.has(s.name) && acceptedReview(latest.get(s.name)))
    .map(s => s.name);
}

/** The latest station at or before an evolved run's active step, in the run's own graph. */
function priorStation(details: RunDetails, byName: Map<string, FloorStation>) {
  const stageOf = new Map(details.nodes.map(n => [n.name, n.stage]));
  const at = (details.active ?? []).flatMap(row => stageOf.get(row.node) ?? []);
  if (!at.length) return undefined;
  const limit = Math.min(...at);
  let best: { stage: number; station: FloorStation } | undefined;
  for (const n of details.nodes) {
    const station = byName.get(n.name);
    if (station && n.stage <= limit && (!best || n.stage > best.stage)) best = { stage: n.stage, station };
  }
  return best?.station;
}

/** Without an active station, a run stands under its nearest station: before a step the profile
 * lacks (a new gate), or between steps under its last executed stage. */
function restingColumn(run: Expedition, byName: Map<string, FloorStation>) {
  const details = run.runDetails;
  if (!details) return 0;
  const prior = priorStation(details, byName);
  if (prior) return prior.col;
  const last = details.executions?.findLast(row => byName.has(row.node));
  return last ? byName.get(last.node)!.col : 0;
}

function pipState(unit: Pick<RunUnit, 'nodes' | 'rejected' | 'accepted'>, name: string): PipState {
  if (unit.rejected.includes(name)) return 'rejected';
  if (unit.nodes.includes(name)) return 'active';
  return unit.accepted.includes(name) ? 'accepted' : 'idle';
}

interface UnitInput {
  runs: Expedition[];
  stations: FloorStation[];
  edges: GraphEdge[];
  live: boolean;
}

function unitOf(run: Expedition, input: UnitInput, byName: Map<string, FloorStation>): RunUnit {
  const { stations, edges, live } = input;
  const nodes = stations.filter(s => s.runs.includes(run)).map(s => s.name);
  const crossed = nodes.length ? runEdges(run, nodes, edges, byName) : [];
  const loops = crossed.filter(e => e.loop);
  const rejected = [...new Set(loops.map(e => e.from))];
  const repairing = [...new Set(loops.map(e => e.to))];
  const accepted = acceptedBy(run, stations, new Set([...nodes, ...rejected]));
  const col = nodes.length ? Math.min(...nodes.map(n => byName.get(n)!.col)) : restingColumn(run, byName);
  const base = { nodes, rejected, accepted };
  return {
    run, col, nodes, rejected, repairing, accepted, x: 0, y: 0,
    status: runMood(run, live, repairing.length > 0), notice: attention(run.runDetails),
    edges: crossed.map(beltKey),
    pips: stations.filter(s => s.col === col).map(s => pipState(base, s.name)),
  };
}

export function runUnits(input: UnitInput) {
  const byName = new Map(input.stations.map(s => [s.name, s]));
  return input.runs.map(run => unitOf(run, input, byName));
}

function capacity(pitch: number, width: number, depth: number) {
  return Math.max(1, Math.floor(width / pitch)) * Math.max(1, Math.floor(depth / pitch));
}

function startOf(run: Expedition) {
  const ms = run.startedMs ?? Date.parse(run.started ?? '');
  return Number.isFinite(ms) ? ms : Infinity;
}

/** Pack each stage's runs into its bay, oldest nearest the gantry. One pitch
 * serves the whole courtyard, so every unit keeps the same size and no run is
 * merged, capped or hidden. */
export function packCourtyard(units: RunUnit[], columns: number[], step: number, front: number): Courtyard {
  const top = front + .12, bottom = HALF_Y - .16;
  const width = step - .16, depth = bottom - top;
  const bays = columns.map(() => [] as RunUnit[]);
  for (const unit of units) bays[unit.col].push(unit);
  const crowd = Math.max(0, ...bays.map(bay => bay.length));
  let pitch = MAX_PITCH;
  while (pitch > MIN_PITCH && capacity(pitch, width, depth) < crowd) pitch -= .02;
  const across = Math.max(1, Math.floor(width / pitch));
  bays.forEach((bay, col) => {
    bay.sort((a, b) => startOf(a.run) - startOf(b.run) || a.run.run.localeCompare(b.run.run));
    bay.forEach((unit, k) => {
      const row = Math.floor(k / across), inRow = Math.min(across, bay.length - row * across);
      unit.x = columns[col] + (k % across - (inRow - 1) / 2) * pitch;
      unit.y = top + pitch * (row + .5);
    });
  });
  return { top, bottom, pitch, order: [...units].sort((a, b) => a.x + a.y - b.x - b.y) };
}
