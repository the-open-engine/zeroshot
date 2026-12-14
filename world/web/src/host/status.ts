import type { RunDetails } from '../generated/snapshot.js';

const waits: Record<string, string> = {
  capacity_unavailable: 'Waiting for capacity',
  plan_concurrency_limit_reached: 'Waiting for a lane',
  technical_concurrency_limit_reached: 'Waiting for capacity',
  prepaid_credits_required: 'Waiting for credits',
  billing_state_stale: 'Checking billing',
  subscription_payment_failed: 'Payment required',
  billing_configuration_error: 'Check billing',
};

const AWAITING = 'Awaiting input';

/** True for the notice `attention` gives a run paused for the operator's reply. */
export function awaitingNotice(notice?: string) {
  return notice === AWAITING;
}

export function attention(details?: RunDetails | null) {
  if (!details || details.result) return '';
  if (details.hasRequest || details.suspensionReason === 'request') return AWAITING;
  if (details.waitingReason && Object.hasOwn(waits, details.waitingReason)) return waits[details.waitingReason];
  return phaseLabel(details);
}

function phaseLabel(details: RunDetails) {
  switch (details.phase) {
    case 'queued': return 'Queued';
    case 'admitted': return 'Preparing';
    case 'suspended': return details.suspensionReason === 'wait' ? 'Waiting for timer' : 'Suspended';
    case 'stopping': return 'Stopping';
    default: return '';
  }
}

const STALLS = new Set(['Payment required', 'Check billing', 'Suspended']);

/** Notices from `attention` that hold a run until someone acts, rather than a wait that clears itself. */
export function stallNotice(notice: string) {
  return STALLS.has(notice);
}

export function runLabel(d?: RunDetails | null) {
  return d?.result?.status || attention(d) || d?.phase;
}

/** A previous observation holds until the next change. Before it, only execution evidence is known. */
export function observedStatus(details: RunDetails, at: number, finished: boolean) {
  const last = details.observations?.findLast(row => row.at <= at);
  if (finished) return { ...details, active: [], observations: undefined };
  const active = last?.active ?? details.executions.filter(e => e.state === 'running').map(e => ({ node: e.node, executionId: e.id }));
  const phase = last?.phase ?? (active.length ? 'running' : 'unknown');
  return {
    ...details, phase, active, observations: undefined, endedAt: undefined,
    hasRequest: last?.hasRequest, waitingReason: last?.waitingReason, suspensionReason: last?.suspensionReason,
  };
}

export function hostedFields(details: RunDetails) {
  const names = [...new Set(details.active?.map(w => w.node))];
  const crew = details.active?.map(({ node, model, executionId, workerId }) =>
    ({ step: node, model, executionId, workerId, active: true }));
  return {
    state: details.phase, outcome: details.result?.status, endedMs: details.endedAt, crew,
    step: names.join(' + ') || runLabel(details),
  };
}
