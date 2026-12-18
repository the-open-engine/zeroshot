import { observedStatus } from './host/status.js';
import type { Expedition } from './factory-types';
import type { RunExecution, RunDetails } from './generated/snapshot';
export type { RunExecution, RunDetails } from './generated/snapshot';

export function issueRef(e: Expedition) {
  const issue = e.runDetails?.issueNumber;
  return issue ? '#' + issue : '';
}

export function workTitle(e: Expedition) {
  const ref = issueRef(e);
  const title = e.title?.trim();
  if (!ref) return title || e.run;
  if (!title || title === e.run || title === ref) return ref;
  return title.startsWith(ref + ' ') ? title : ref + ' ' + title;
}

interface Progress {
  iterations: Map<string, number>;
  states: Map<string, string>;
  iteration: number;
  rejected: Set<string>;
  repairing: boolean;
}
const cache = new WeakMap<RunDetails, Progress>();

function rejectedExecution(row: RunExecution) {
  return Object.values(row.outcome?.signals || {}).includes('rejected');
}

function indexVisit(result: Progress, visits: Map<string, Set<string>>, row: RunExecution) {
  const path = JSON.stringify([row.node, row.mapIndices || []]);
  const instances = visits.get(path) || new Set<string>();
  instances.add(row.instance);
  visits.set(path, instances);
  result.iterations.set(row.id, instances.size);
  result.iteration = Math.max(result.iteration, instances.size);
  result.states.set(row.node, row.outcome?.status === 'error' ? 'failed' : row.state);
  return instances.size;
}

/** Build once per snapshot, so canvas frames reuse indexed progress. */
function progress(details: RunDetails): Progress {
  const previous = cache.get(details);
  if (previous) return previous;
  const result: Progress = { iterations: new Map(), states: new Map(), iteration: 1, rejected: new Set(), repairing: false };
  const visits = new Map<string, Set<string>>();
  const workers = new Set(details.nodes.filter(n => n.kind === 'step').map(n => n.name));
  let repeatedWorker = false;
  for (const row of details.executions) {
    const iteration = indexVisit(result, visits, row);
    result.rejected.delete(row.node);
    if (rejectedExecution(row)) result.rejected.add(row.node);
    if (row.state === 'running' && iteration > 1 && workers.has(row.node)) repeatedWorker = true;
  }
  for (const row of details.active || []) result.states.set(row.node, 'running');
  result.repairing = repeatedWorker && details.executions.some(rejectedExecution);
  cache.set(details, result);
  return result;
}

/** Count distinct node visits per mapped path; provider retries share a node instance. */
export function nodeIteration(details: RunDetails, execution: RunExecution) {
  return progress(details).iterations.get(execution.id) || 1;
}

export function runNodeState(details: RunDetails, name: string) {
  return progress(details).states.get(name) || 'pending';
}

export function runIteration(details: RunDetails) {
  return progress(details).iteration;
}

export function runNodeRejected(details: RunDetails, name: string) {
  return progress(details).rejected.has(name);
}

export function runRepairing(details: RunDetails) {
  return progress(details).repairing;
}

export function projectRunDetails(details: RunDetails | null | undefined, at: number): RunDetails | null {
  if (!details) return null;
  const finished = details.endedAt != null ? details.endedAt <= at
    : details.observations?.findLast(row => row.at <= at)?.phase === 'finished';
  const executions = details.executions.filter(e => e.startedAt != null ? e.startedAt <= at
    : e.endedAt != null && e.endedAt <= at).map(e =>
    e.endedAt == null || e.endedAt > at ? { ...e, state: 'running' as const, endedAt: undefined, outcome: undefined } : e);
  const result = { ...details, executions, allowedActions: undefined, hasRequest: undefined,
    waitingReason: undefined, suspensionReason: undefined, active: executions.filter(e => e.state === 'running').map(e => ({ node: e.node })),
    phase: finished ? details.phase : 'running', result: finished ? details.result : undefined,
    delivery: finished ? details.delivery : undefined };
  return details.source === 'hosted' ? observedStatus(result, at, finished) : result;
}
