/** Pure model of what happened when: every commit, run, change, queue item and agent session in the timeline's scope. */
import { type TownId, factoryById, townIdOf, attachedTownId } from './repository-bindings.js';
import type { Workflow } from './activity-types.js';
import type { Expedition, ExternalAgent, Factory, Frame } from './factory-types.js';
import type { AppState } from './world-types.js';
import { timelineMs } from './projection-index.js';
import { isVisible } from './selectors.js';

/** `weight` things happened in repository `townId` (empty when unattached) between `fromMs` and `toMs`. */
export type ActivityVisitor = (townId: TownId, fromMs: number, toMs: number, weight: number) => void;
type Moment = number | null | undefined;

/** One thing that happened somewhere between its earliest and latest known moment. */
function visitWeighted(townId: TownId, visit: ActivityVisitor, moments: Moment[], weight = 1) {
  let lo = Infinity;
  let hi = -Infinity;
  for (const ms of moments) {
    if (ms == null || !isFinite(ms)) continue;
    if (ms < lo) lo = ms;
    if (ms > hi) hi = ms;
  }
  if (lo <= hi) visit(townId, lo, hi, weight);
}

function visitOnce(townId: TownId, visit: ActivityVisitor, a: Moment, b: Moment, c?: Moment) {
  visitWeighted(townId, visit, [a, b, c], 1);
}

function visitPairs<K extends string>(townId: TownId, visit: ActivityVisitor, items: Partial<Record<K, number | null>>[] | undefined, k1: K, k2: K) {
  for (const item of items || []) visitOnce(townId, visit, item[k1], item[k2]);
}

function visitWorkflows(townId: TownId, visit: ActivityVisitor, workflows: Workflow[] | null | undefined, weight = 1) {
  for (const wf of workflows || []) {
    for (const j of wf.jobs || []) visitWeighted(townId, visit, [j.scheduledMs, j.startedMs, j.finishedMs], weight);
  }
}

/** Commit history: each settlement frame carries the commit count so far, so the growth between frames is the work. */
function visitCommits(townId: TownId, visit: ActivityVisitor, f: Factory) {
  const frames = f.settlement?.timeline;
  const ms = timelineMs(frames);
  if (!frames || !ms) return;
  let prev = -1;
  for (let i = 0; i < ms.length; i++) {
    if (!isFinite(ms[i])) continue;
    const grown = Math.max(0, (frames[i].total || 0) - (prev < 0 ? 0 : frames[prev].total || 0));
    visit(townId, prev < 0 ? ms[i] : ms[prev], ms[i], grown);
    prev = i;
  }
}

interface FactoryWeights { run?(steps: unknown[] | undefined): number; opJob?: number }

function visitFactory(townId: TownId, visit: ActivityVisitor, f: Factory, weights?: FactoryWeights) {
  visitCommits(townId, visit, f);
  for (const r of f.runTimeline || []) visitWeighted(townId, visit, [r.startedMs, r.endedMs], weights?.run ? weights.run(r.steps) : 1);
  visitPairs(townId, visit, f.ledgerTimeline, 'startedMs', 'atMs');
  visitPairs(townId, visit, f.changeTimeline, 'appliedMs', 'resolvedMs');
  visitPairs(townId, visit, f.queueTimeline, 'createdMs', 'closedMs');
  visitWorkflows(townId, visit, f.operations && f.operations.workflows, weights?.opJob ?? 1);
}

function visitSessions(visit: ActivityVisitor, items: (Expedition | ExternalAgent)[], factories: Factory[], included: Set<TownId>) {
  for (const item of items || []) {
    const townId = attachedTownId(factories, item);
    if (included.has(townId)) visitOnce(townId, visit, item.startedMs, item.endedMs);
  }
}

/** The focused repository, or every visible one. */
export function scopedFactories(state: AppState) {
  const factories = state.factories || [];
  const cand = factoryById(factories, state.focusTownId);
  const focused = state.focusTownId !== '' && isVisible(state, cand) && !cand.error ? cand : null;
  const scoped = focused ? [focused] : factories.filter(f => isVisible(state, f) && !f.error);
  return { focused, scoped };
}

/** Visit everything that happened in the timeline's scope. The timeline's range and the video's pacing both read this. */
export function forEachScopedActivity(state: AppState, visit: ActivityVisitor) {
  const factories = state.factories || [];
  const { focused } = scopedFactories(state);
  const focusedTown = focused ? state.focusTownId : '';
  const included = new Set<TownId>();
  factories.forEach((f) => {
    const townId = townIdOf(f);
    if (focused ? townId === focusedTown : isVisible(state, f) && !f.error) {
      included.add(townId);
      visitFactory(townId, visit, f);
    }
  });
  // Unattached sessions belong only to an unfiltered overview.
  if (!focused && !state.onlyActive && !state.onlyFactories && !state.onlyWorked24h) included.add('');
  visitSessions(visit, state.expeditionTimeline, factories, included);
  visitSessions(visit, state.externalAgentTimeline, factories, included);
}

/** `buckets` equal slices of [minT, maxT]. */
interface Slices { minT: number; maxT: number; buckets: number }

/** Add `weight` of work between `from` and `to` to the slices it overlaps; work with a duration is spread across it. */
function spread(curve: Float64Array, slices: Slices, from: number, to: number, weight: number) {
  const { minT, maxT, buckets } = slices;
  const width = (maxT - minT) / buckets;
  if (!(weight > 0) || !Number.isFinite(weight + from + to) || to < minT || from > maxT) return;
  const slot = (ms: number) => Math.max(0, Math.min(buckets - 1, Math.floor((ms - minT) / width)));
  if (to <= from) { curve[slot(from)] += weight; return; }
  const a = Math.max(from, minT);
  const b = Math.min(to, maxT);
  const density = weight / (to - from);
  for (let i = slot(a); i <= slot(b); i++) {
    const overlap = Math.min(b, minT + (i + 1) * width) - Math.max(a, minT + i * width);
    if (overlap > 0) curve[i] += density * overlap;
  }
}

function curveOf<K>(curves: Map<K, Float64Array>, key: K, buckets: number) {
  let curve = curves.get(key);
  if (!curve) { curve = new Float64Array(buckets); curves.set(key, curve); }
  return curve;
}

/** How much happened in each of `buckets` equal slices of [minT, maxT], per repository. */
export function activityByRepository(state: AppState, minT: number, maxT: number, buckets: number) {
  const curves = new Map<TownId, Float64Array>();
  if (!(maxT > minT)) return curves;
  forEachScopedActivity(state, (townId, from, to, weight) => {
    if (weight) spread(curveOf(curves, townId, buckets), { minT, maxT, buckets }, from, to, weight);
  });
  return curves;
}

/** Add how much each folder's commit count grew from one frame to the next. */
function spreadFolderGrowth(curves: Map<string, Float64Array>, slices: Slices, span: { before?: Frame; now: Frame; fromMs: number; toMs: number }) {
  for (const [name, count] of Object.entries(span.now.folders || {})) {
    const grown = count - (span.before?.folders?.[name] || 0);
    if (grown > 0) spread(curveOf(curves, name, slices.buckets), slices, span.fromMs, span.toMs, grown);
  }
}

/** Commits per top-level folder of one repository, in the same slices: the growth of each folder's count between frames. */
function folderCurves(f: Factory, slices: Slices) {
  const curves = new Map<string, Float64Array>();
  const frames = f.settlement?.timeline;
  const ms = timelineMs(frames);
  if (!frames || !ms) return curves;
  let prev = -1;
  for (let i = 0; i < ms.length; i++) {
    if (!isFinite(ms[i])) continue;
    spreadFolderGrowth(curves, slices, { before: frames[prev], now: frames[i], fromMs: prev < 0 ? ms[i] : ms[prev], toMs: ms[i] });
    prev = i;
  }
  return curves;
}

/** Where inside each repository in scope the commits landed: one curve per top-level folder. */
export function activityByFolder(state: AppState, minT: number, maxT: number, buckets: number) {
  const byRepository = new Map<TownId, Map<string, Float64Array>>();
  if (!(maxT > minT)) return byRepository;
  const { scoped } = scopedFactories(state);
  (state.factories || []).forEach((f) => {
    const townId = townIdOf(f);
    if (scoped.includes(f)) byRepository.set(townId, folderCurves(f, { minT, maxT, buckets }));
  });
  return byRepository;
}

const RUN_BASE_WEIGHT = 8;
/** An hour of a coding agent's work counts like a Zeroshot run, so the camera stays with agents for as long as they work. */
const AGENT_HOUR_WEIGHT = RUN_BASE_WEIGHT;
/** The least a stretch of agent work counts, however short. */
const AGENT_SPAN_MIN_WEIGHT = 0.5;
const OP_JOB_WEIGHT = 0.1;

function runWeight(steps: unknown[] | undefined) {
  return Math.max(RUN_BASE_WEIGHT, steps?.length || 0);
}

const DIRECTOR_WEIGHTS: FactoryWeights = { run: runWeight, opJob: OP_JOB_WEIGHT };

const agentWeight = (from: Moment, to: Moment) => Math.max(AGENT_SPAN_MIN_WEIGHT,
  from != null && to != null && to > from ? (AGENT_HOUR_WEIGHT * (to - from)) / 3600_000 : 0);

function visitAgentSpans(townId: TownId, visit: ActivityVisitor, a: ExternalAgent) {
  if (a.spans?.length) {
    for (const [sMs, eMs] of a.spans) visitWeighted(townId, visit, [sMs, eMs], agentWeight(sMs, eMs));
    return;
  }
  visitWeighted(townId, visit, [a.startedMs, a.endedMs], agentWeight(a.startedMs, a.endedMs));
}

/** Director-weighted per-repository activity so Zeroshot runs and coding agents are not drowned out by cron ops. */
export function directorActivityByRepository(state: AppState, minT: number, maxT: number, buckets: number) {
  const curves = new Map<TownId, Float64Array>();
  if (!(maxT > minT)) return curves;
  const slices: Slices = { minT, maxT, buckets };
  const visit: ActivityVisitor = (townId, from, to, weight) => {
    if (weight) spread(curveOf(curves, townId, buckets), slices, from, to, weight);
  };
  const factories = state.factories || [];
  const { scoped } = scopedFactories(state);
  const included = new Set<TownId>();
  factories.forEach((f) => {
    const townId = townIdOf(f);
    if (!scoped.includes(f)) return;
    included.add(townId);
    visitFactory(townId, visit, f, DIRECTOR_WEIGHTS);
  });
  for (const e of state.expeditionTimeline || []) {
    const townId = attachedTownId(factories, e);
    if (included.has(townId)) visitWeighted(townId, visit, [e.startedMs, e.endedMs], runWeight(e.steps));
  }
  for (const a of state.externalAgentTimeline || []) {
    const townId = attachedTownId(factories, a);
    if (included.has(townId)) visitAgentSpans(townId, visit, a);
  }
  return curves;
}

const overlap = (from: number, to: number, minT: number, maxT: number) => Math.max(0, Math.min(to, maxT) - Math.max(from, minT));

/** How many coding-agent sessions and Zeroshot runs worked in `range`, for how long in all, and how long in each repository. */
/** How long an agent session or a run worked inside `range`: its recorded spans, or from its start to its end. */
function workedIn(item: { startedMs?: number | null; endedMs?: number | null; spans?: number[][] }, range: [number, number], nowMs: number) {
  if (item.startedMs == null) return 0;
  const spans = item.spans?.length ? item.spans : [[item.startedMs, item.endedMs ?? nowMs]];
  return spans.reduce((sum, [from, to]) => sum + overlap(from, to, ...range), 0);
}

function sessionWork(state: AppState, included: Set<TownId>, range: [number, number]) {
  const factories = state.factories || [];
  const nowMs = Date.now();
  const worked = new Map<TownId, number>();
  let sessions = 0;
  let ms = 0;
  for (const item of [...(state.externalAgentTimeline || []), ...(state.expeditionTimeline || [])]) {
    const townId = attachedTownId(factories, item);
    if (!included.has(townId)) continue;
    const done = workedIn(item, range, nowMs);
    if (!(done > 0)) continue;
    sessions += 1;
    ms += done;
    worked.set(townId, (worked.get(townId) || 0) + done);
  }
  return { sessions, ms, worked };
}

/** What happened between `minT` and `maxT` in the timeline's scope: repositories with work, agent sessions and their hours, and commits. */
export function rangeTotals(state: AppState, minT: number, maxT: number) {
  const factories = state.factories || [];
  const { scoped } = scopedFactories(state);
  const included = new Set(factories.flatMap((f) => { const townId = townIdOf(f); return (scoped.includes(f) ? [townId] : []); }));
  const { sessions, ms, worked } = sessionWork(state, included, [minT, maxT]);
  const active = new Set(worked.keys());
  let commits = 0;
  for (const townId of included) {
    visitCommits(townId, (_, from, to, grown) => {
      const share = to > from ? overlap(from, to, minT, maxT) / (to - from) : Number(from >= minT && from <= maxT);
      if (grown * share > 0) { commits += grown * share; active.add(townId); }
    }, factoryById(factories, townId));
  }
  return { repositories: active.size, agents: sessions, agentHours: ms / 3600_000, commits: Math.round(commits) };
}

/** How much happened in each slice across every repository in scope. */
export function totalActivity(curves: Map<TownId, Float64Array>, buckets: number) {
  const total = new Float64Array(buckets);
  for (const curve of curves.values()) for (let i = 0; i < buckets; i++) total[i] += curve[i];
  return total;
}

export function activityCurve(state: AppState, minT: number, maxT: number, buckets: number) {
  return totalActivity(activityByRepository(state, minT, maxT, buckets), buckets);
}

/** Finite, peak-normalized density. Empty windows stay flat, with no invented baseline. */
export function activityDensity(state: AppState, minT: number, maxT: number, buckets = 64) {
  const count = Math.max(1, Math.min(512, Math.floor(buckets) || 1));
  if (!Number.isFinite(minT) || !Number.isFinite(maxT)) return new Float64Array(count);
  const curve = activityCurve(state, minT, maxT, count);
  const peak = Math.max(...curve);
  return peak > 0 ? curve.map(value => value / peak) : curve;
}
