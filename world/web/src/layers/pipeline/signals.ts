/** Evidence available in both live and projected snapshots, keyed independently of array order. */
import type { AgentHealth } from '../../agent-health';
import type { Run, Lane } from '../../activity-types';
import { timelineMs } from '../../projection-index';
import type { WorkItem } from '../../activity-types';
import type { Compound } from '../../world-types';
import type { WorldPulseEvent } from './types';
import { milestoneComplete, milestoneKey } from '../../build-lifecycle';
import { parseTsMs } from '../../time';
export type FeedbackSignal = Pick<WorldPulseEvent, 'kind' | 'text' | 'tone' | 'x' | 'y' | 'z'> & { occurredAtMs?: number };
const FAILED = new Set(['failed', 'error', 'errored']);
const PASSED = new Set(['succeeded', 'success', 'completed', 'passed']);

function atDistrict(comp: Compound, folder?: string | null) {
  const d = folder ? comp.districtMap.get(folder) : undefined;
  return d ? { x: d.x, y: d.y, z: 38 } : { x: comp.cx, y: comp.cy, z: (comp.peakZ || 40) + 16 };
}
function addMilestones(comp: Compound, out: Map<string, FeedbackSignal>, ref: number) {
  const add = (ep: WorkItem, complete: boolean, occurredAtMs?: number) => {
    if (!complete) return;
    const placed = comp.epics.find(e => milestoneKey(e) === milestoneKey(ep));
    const pos = placed ? { x: placed.x, y: placed.y, z: 42 } : atDistrict(comp);
    out.set(milestoneKey(ep), { ...pos, occurredAtMs, kind: 'milestone', text: 'Milestone complete', tone: 'gold' });
  };
  for (const ep of comp.epics) add(ep, milestoneComplete(ep, comp.epochMs));
  for (const ep of comp.f.epicTimeline || []) {
    const closed = ep.closedMs ?? parseTsMs(ep.closedAt);
    add(ep, closed != null && closed <= ref, closed ?? undefined);
  }
}
const runEnd = (run: Run) => run.endedMs ?? parseTsMs(run.ended || run.finished);

function runSignal(comp: Compound, run: Run, ref: number): FeedbackSignal | null {
  const end = runEnd(run);
  if (end == null || end > ref) return null;
  const failed = FAILED.has(run.outcome || '');
  if (!failed && !PASSED.has(run.outcome || '')) return null;
  return { ...atDistrict(comp, run.folders?.[0]), occurredAtMs: end, kind: failed ? 'failure' : 'delivery', text: failed ? 'Run failed' : 'Run complete', tone: failed ? 'bad' : 'ok' };
}
function addRunResults(comp: Compound, out: Map<string, FeedbackSignal>, ref: number) {
  for (const run of comp.f.runTimeline || []) {
    const signal = runSignal(comp, run, ref);
    if (signal) out.set(`run:${run.id}`, signal);
  }
}
function lanePosition(comp: Compound, lane: Lane) {
  return atDistrict(comp, lane.diff?.folders?.[0] || lane.crew?.[0]?.folder);
}
const hasStall = (subject: AgentHealth) => subject.health?.some(h => h.kind === 'quiet-stall');

function addLaneSignals(comp: Compound, out: Map<string, FeedbackSignal>) {
  for (const lane of comp.pf.lanes || []) {
    const key = `run:${lane.run || lane.lane}`;
    if (FAILED.has(lane.state || "") && !out.has(key)) out.set(key, { ...lanePosition(comp, lane), kind: 'failure', text: 'Run failed', tone: 'bad' });
  }
  addLaneStalls(comp, out);
  if (comp.pf.stalled) out.set('stall:repo', { ...atDistrict(comp), kind: 'stall', text: 'Delivery stalled', tone: 'warn' });
}
function addLaneStalls(comp: Compound, out: Map<string, FeedbackSignal>) {
  // Lane health and loop iterations are current samples, not part of the historical run contract.
  if (!comp.liveMode) return;
  for (const lane of comp.pf.lanes || []) {
    if (hasStall(lane)) {
      out.set(`stall:${lane.lane}:${lane.run}`, { ...lanePosition(comp, lane), kind: 'stall', text: 'Run stalled', tone: 'warn' });
      continue;
    }
    const iter = lane.checkpoints?.loopIteration || 0;
    if (lane.state === 'running' && iter >= 2) {
      out.set(`repair:${lane.lane}:${lane.run || ''}:${iter}`, { ...lanePosition(comp, lane), kind: 'repair', text: `Repair #${iter}`, tone: 'cyan' });
    }
  }
}
function addWorkerSignals(comp: Compound, out: Map<string, FeedbackSignal>) {
  for (const worker of comp.extWorking) {
    if (hasStall(worker.a)) out.set(`stall:agent:${worker.a.id}`, { ...atDistrict(comp, worker.a.folder), kind: 'stall', text: 'Worker stalled', tone: 'warn' });
  }
}
function addExpeditionStalls(comp: Compound, out: Map<string, FeedbackSignal>) {
  // Like lane health, expedition health has no recorded observation epoch.
  if (!comp.liveMode) return;
  for (const { e } of comp.exps) {
    if (hasStall(e)) out.set(`stall:exp:${e.run}`, { ...atDistrict(comp, e.folder), kind: 'stall', text: 'Run stalled', tone: 'warn' });
  }
}
function deliverySignal(comp: Compound, item: WorkItem): FeedbackSignal {
  const merge = item.delivered && /\/pull\/\d+/.test(item.link || '');
  return { ...atDistrict(comp), occurredAtMs: item.atMs ?? parseTsMs(item.at) ?? undefined, kind: item.bad ? 'failure' : merge ? 'merge' : 'delivery', text: item.bad ? 'Delivery failed' : merge ? 'PR merged' : 'Delivered', tone: item.bad ? 'bad' : 'gold' };
}
function addDeliverySignals(comp: Compound, out: Map<string, FeedbackSignal>) {
  for (const item of comp.pf.history || []) {
    if (!item.delivered && !item.bad) continue;
    out.set(`delivery:${item.id || item.number || item.at}`, deliverySignal(comp, item));
  }
  for (const failure of comp.pipeline?.scrapyard?.failures || []) {
    if (failure.source === 'health') continue;
    out.set(`failure:${failure.id}`, { ...atDistrict(comp), occurredAtMs: failure.atMs, kind: 'failure', text: 'Build failed', tone: 'bad' });
  }
}
function addPrSignals(comp: Compound, out: Map<string, FeedbackSignal>) {
  const yard = comp.pipeline?.prYard;
  if (!yard) return;
  for (const pr of yard.bays) {
    if (pr.ci !== 'passing' && pr.ci !== 'failing') continue;
    out.set(`pr:${pr.number}:${pr.ci}`, { x: yard.x, y: yard.y, z: 32, kind: 'ci', text: pr.ci === 'passing' ? 'Checks passed' : 'Checks failed', tone: pr.ci === 'passing' ? 'ok' : 'bad' });
  }
}
/** Count recorded commit frames, never interpolated growth between frames. */
export function observedCommits(comp: Compound) {
  if (comp.epochMs == null) return comp.snap.totalCommits;
  const frames = comp.f.settlement?.timeline;
  const times = timelineMs(frames);
  if (!times || !frames) return 0;
  let lo = 0, hi = times.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (times[mid] <= comp.epochMs) lo = mid + 1;
    else hi = mid;
  }
  return frames[lo - 1]?.total || 0;
}
export function feedbackSignals(comp: Compound, nowMs: number) {
  const out = new Map<string, FeedbackSignal>();
  addMilestones(comp, out, comp.epochMs ?? nowMs);
  addRunResults(comp, out, comp.epochMs ?? nowMs);
  addLaneSignals(comp, out);
  addWorkerSignals(comp, out);
  addExpeditionStalls(comp, out);
  addPrSignals(comp, out);
  addDeliverySignals(comp, out);
  return out;
}
