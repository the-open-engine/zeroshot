import type { RunObservation } from '../generated/snapshot.js';
import type { WorldRun, WorldTransition, WorldWorker } from './model.js';

function workers(rows: readonly WorldWorker[]) {
  const ids = new Set<string>();
  const nodes = new Set<string>();
  const unnamed = new Set<string>();
  return rows.map(({ node, model, executionId, workerId }) => {
    if (!node?.trim()) throw new Error('Missing worker node');
    if (executionId !== undefined) {
      if (!executionId.trim() || ids.has(executionId)) throw new Error('Invalid worker execution ID');
      ids.add(executionId);
    } else {
      unnamed.add(node);
    }
    if (nodes.has(node) && unnamed.has(node)) throw new Error('Parallel workers require execution IDs');
    nodes.add(node);
    return { node, model, executionId, workerId };
  });
}

/** Live and replay use the same facts. Grants never enter the transition history. */
export function activity(run: WorldRun | WorldTransition, at: number): RunObservation {
  const { phase } = run;
  return {
    at, phase, hasRequest: run.hasRequest === true,
    active: phase === 'running' || phase === 'stopping' ? workers(run.workers) : [],
    waitingReason: phase === 'queued' || phase === 'admitted' ? run.waitingReason : undefined,
    suspensionReason: phase === 'suspended' ? run.reason : undefined,
  };
}

export function observations(run: WorldRun, current: RunObservation) {
  const history = (run.transitions ?? []).map(row => activity(row, Date.parse(row.at)));
  let last = Date.parse(run.startedAt);
  const end = run.phase === 'finished' ? Date.parse(run.endedAt) : current.at;
  for (const row of history) {
    if (!Number.isFinite(row.at) || row.at < last || row.at > end) throw new Error('Unordered run transition');
    last = row.at;
  }
  return appendObservations(history, current);
}

function sameWorkers(a: WorldWorker[] = [], b: WorldWorker[] = []) {
  return a.length === b.length && a.every((worker, i) => {
    const other = b[i];
    return worker.node === other.node && worker.model === other.model
      && worker.executionId === other.executionId && worker.workerId === other.workerId;
  });
}

function sameState(a: RunObservation, b: RunObservation) {
  return a.phase === b.phase && a.hasRequest === b.hasRequest && a.waitingReason === b.waitingReason
    && a.suspensionReason === b.suspensionReason && sameWorkers(a.active, b.active);
}

export function appendObservations(history: RunObservation[], current: RunObservation) {
  const prev = history.at(-1);
  if (prev && sameState(prev, current)) return history.length <= 256 ? history : history.slice(-256);
  // Live history is bounded. Before the retained window, use execution evidence or report unknown.
  const keep = prev?.at === current.at ? history.slice(0, -1) : history;
  return [...keep.slice(-255), current];
}
