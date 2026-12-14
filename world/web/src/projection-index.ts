/** Pure temporal indexing, WeakMap caches (no mutation of replay projections). */
import type { Job, Run, StepSpan, Workflow } from './activity-types.js';
import type { Factory, Frame } from './factory-types.js';
import type { WorldSnapshot } from './types.js';
import { parseTsMs } from './time.js';

export const projCache = new WeakMap<Factory, { epochMs: number; pf: Factory }>();
const timelineMsCache = new WeakMap<Frame[], number[]>();
const indexedFactories = new WeakMap<Factory, boolean>();

export function timelineMs(tl: Frame[] | undefined) {
  if (!tl || !tl.length) return null;
  let cached = timelineMsCache.get(tl);
  if (!cached || cached.length !== tl.length) {
    cached = tl.map(fr => Date.parse(fr.at));
    timelineMsCache.set(tl, cached);
  }
  return cached;
}

function indexWorkflowJobs(workflows: Workflow[] | null | undefined) {
  for (const wf of workflows || []) {
    for (const j of wf.jobs || []) {
      j.scheduledMs = parseTsMs(j.scheduled);
      j.startedMs = parseTsMs(j.started);
      j.finishedMs = parseTsMs(j.finished);
    }
  }
}

function indexIntervals<K extends string, M extends string>(
  items: (Partial<Record<K, string | null>> & Partial<Record<M, number | null>>)[] | undefined,
  startKey: K, endKey: K, outStart: M, outEnd: M,
) {
  for (const item of items || []) {
    const indexed: Partial<Record<M, number | null>> = item;
    indexed[outStart] = parseTsMs(item[startKey]) ?? indexed[outStart];
    indexed[outEnd] = parseTsMs(item[endKey]) ?? indexed[outEnd];
  }
}

export function indexFactory(f: Factory) {
  if (!f || f.error) return;
  projCache.delete(f);
  indexIntervals(f.runTimeline, 'started', 'ended', 'startedMs', 'endedMs');
  indexIntervals(f.ledgerTimeline, 'started', 'at', 'startedMs', 'atMs');
  indexIntervals(f.changeTimeline, 'appliedAt', 'resolvedAt', 'appliedMs', 'resolvedMs');
  indexIntervals(f.queueTimeline, 'createdAt', 'closedAt', 'createdMs', 'closedMs');
  indexIntervals(f.epicTimeline, 'createdAt', 'closedAt', 'createdMs', 'closedMs');
  indexIntervals(f.alertTimeline, 'createdAt', 'closedAt', 'createdMs', 'closedMs');
  indexWorkflowJobs(f.operations && f.operations.workflows);
  indexedFactories.set(f, true);
}

export function indexTemporalData(state: Pick<WorldSnapshot, 'factories' | 'expeditionTimeline' | 'externalAgentTimeline'>) {
  for (const f of state.factories || []) indexFactory(f);
  indexIntervals(state.expeditionTimeline, 'started', 'ended', 'startedMs', 'endedMs');
  for (const a of state.externalAgentTimeline || []) {
    a.startedMs = parseTsMs(a.startedAt || a.started) ?? a.startedMs;
    a.endedMs = parseTsMs(a.endedAt || a.ended) ?? a.endedMs;
  }
}

export function extractStepSpans(run: Run) {
  if (Array.isArray(run.stepSpans)) return run.stepSpans;
  if (Array.isArray(run.steps) && run.steps.length && Array.isArray(run.steps[0])) return run.steps as StepSpan[];
  return null;
}
