/** Pure domain selectors for settlements, agents, visibility filters, and vitality. */
import { type TownId, townIdOf, factoryById, attachedTownId, factoryTownId } from './repository-bindings.js';
import type { Workflow } from './activity-types.js';
import type { Expedition, ExternalAgent, Factory, Settlement } from './factory-types.js';
import type { AppState } from './world-types.js';
import { VITALITY_DEAD_DAYS } from './constants.js';
import { lastWorkAt, passesWorkFilter } from './recent-work.js';
import { timelineMs } from './projection-index.js';
import { expeditionsAt, externalAgentsAt, projectFactoryAt } from './projection.js';
import { isExcludedFromMap } from './target-visibility.js';

const lastCommitMsCache = new WeakMap<Settlement, number>();

export function isMeta(f: Factory) { return !!(f && !f.error && f.targets && f.targets.length); }
export function isRepo(f: Pick<Factory, "kind">) { return !!(f && f.kind === 'repo'); }

export function hasRunningOperation(f: Factory) {
  return !!(f && !f.error && f.operations && (f.operations.workflows || []).some(w => w.state === 'running'));
}

export function focusJob(group: Workflow) {
  return group.jobs.find(job => job.state === group.state) || group.jobs[0];
}

function sessionsFor<T extends Expedition | ExternalAgent>(factories: Factory[], f: Factory, sessions: T[]) {
  if (!f || f.error) return [];
  const townId = factoryTownId(factories, f);
  return townId === '' ? [] : sessions.filter(session => attachedTownId(factories, session) === townId);
}

export function activeExpsFor(state: AppState, f: Factory, epochMs: number | null = null) {
  return sessionsFor(state.factories, f, expeditionsAt(state, epochMs));
}

export function externalAgentsFor(state: AppState, f: Factory, epochMs: number | null = null) {
  return sessionsFor(state.factories, f, externalAgentsAt(state, epochMs));
}

export function workingExternalFor(state: AppState, f: Factory, epochMs: number | null = null) {
  return externalAgentsFor(state, f, epochMs).filter(a => a.state === 'working');
}

export function externalById(state: AppState, id: string | undefined, epochMs: number | null = null) {
  const cur = externalAgentsAt(state, epochMs).find(a => a.id === id);
  if (epochMs != null) return cur || null;
  return cur || (state.externalAgents || []).find(a => a.id === id)
    || (state.externalAgentTimeline || []).find(a => a.id === id) || null;
}

export function working(state: AppState, f: Factory, epochMs: number | null = null) {
  if (!f || f.error) return false;
  const pf = projectFactoryAt(f, epochMs);
  return (pf.lanes || []).some(l => l.state === 'running')
    || activeExpsFor(state, f, epochMs).length > 0
    || workingExternalFor(state, f, epochMs).length > 0;
}

export function isActive(state: AppState, f: Factory, epochMs: number | null = null) {
  if (!f || f.error) return false;
  const pf = projectFactoryAt(f, epochMs);
  return working(state, pf, epochMs) || hasRunningOperation(pf);
}

const DAY_MS = 86_400_000;

/** The start of the last UTC day with a commit at or before `epochMs`, or null before the first. */
function lastCommitDayMs(days: number[] | undefined, epochMs: number) {
  if (!days?.length) return null;
  const today = Math.floor(epochMs / DAY_MS);
  let lo = 0, hi = days.length - 1, found = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (days[mid] <= today) { found = mid; lo = mid + 1; } else hi = mid - 1;
  }
  return found < 0 ? null : days[found] * DAY_MS;
}

/**
 * Days since the last commit at `epochMs`. The frames sample a long history (one every ~80 commits for a big repo), so
 * the commits between two frames are dated by the settlement's commit days, and a repo people commit to every week
 * never looks abandoned between frames.
 */
function historicalAgeDays(st: Settlement, epochMs: number) {
  const ms = timelineMs(st.timeline);
  if (!ms || epochMs < ms[0]) return null;
  let lastT = ms[0];
  for (let i = 1; i < ms.length; i++) {
    if (ms[i] <= epochMs) lastT = ms[i];
    else break;
  }
  const dayT = lastCommitDayMs(st.commitDays, epochMs);
  if (dayT != null && dayT > lastT) lastT = Math.min(dayT, epochMs);
  return Math.max(0, (epochMs - lastT) / DAY_MS);
}

function metaTargetAgeDays(state: AppState, f: Factory, epochMs: number | null, nowMs: number) {
  const list = state.factories || [];
  const tAges = (f.targets || [])
    .map(name => list.find(item => item && item.factory === name))
    .map(t => (t ? settlementAgeDays(state, t, epochMs, nowMs) : null))
    .filter(v => v != null);
  return tAges.length ? Math.min(...tAges) : null;
}

function cachedLastCommitMs(st: Settlement) {
  let lastMs = lastCommitMsCache.get(st);
  if (lastMs === undefined) {
    lastMs = st.lastAt ? Date.parse(st.lastAt) : NaN;
    lastCommitMsCache.set(st, lastMs);
  }
  return lastMs;
}

/** Git age only; agent activity belongs to settlementAgeDays and never changes commit metadata. */
export function lastCommitAgeDays(st: Settlement | undefined, epochMs: number | null = null, nowMs = Date.now()) {
  if (!st) return null;
  if (epochMs != null && st.timeline?.length) return historicalAgeDays(st, epochMs);
  const lastMs = cachedLastCommitMs(st);
  const refNow = epochMs ?? nowMs;
  return isFinite(lastMs) && lastMs <= refNow ? (refNow - lastMs) / 86400000 : null;
}

export function settlementAgeDays(state: AppState, f: Factory, epochMs: number | null = null, nowMs = Date.now()): number | null {
  if (!f || f.error) return null;
  if (isActive(state, f, epochMs)) return 0;
  if (isMeta(f) && !f.settlement?.lastAt) return metaTargetAgeDays(state, f, epochMs, nowMs);
  const commitAge = lastCommitAgeDays(f.settlement, epochMs, nowMs);
  if (epochMs != null) return commitAge;
  return ageWithRecentWork(state, f, commitAge, nowMs);
}

function ageWithRecentWork(state: AppState, f: Factory, commitAge: number | null, nowMs: number) {
  const work = lastWorkAt(state, f);
  const workAge = work == null ? null : Math.max(0, (nowMs - work) / 86400000);
  // Auto-discovered villages age with agent activity, even if their Git history is old.
  if (f.auto) return workAge ?? commitAge;
  return workAge == null ? commitAge : Math.min(commitAge ?? Infinity, workAge);
}

export function vitalityFromDays(days: number | null) {
  if (days == null || !isFinite(days)) return 1;
  const eff = Math.max(0, days - 2);
  return Math.max(0, Math.min(1, 1 - Math.log1p(eff / 10) / Math.log1p((VITALITY_DEAD_DAYS - 2) / 10)));
}

/** Ruins start after about six weeks without activity (dormancy 0.55), are half way at about three months and complete at `VITALITY_DEAD_DAYS`. */
const RUIN_ONSET = 0.55;

export function ruinFromDormancy(dormancy: number) {
  return Math.max(0, Math.min(1, ((dormancy || 0) - RUIN_ONSET) / (1 - RUIN_ONSET)));
}

export function isVisible(state: AppState, f: Factory) {
  if (!f) return false;
  if (isExcludedFromMap(state, f, isActive)) return false;
  if (state.onlyFactories && isRepo(f)) return false;
  if (!passesWorkFilter(state, f)) return false;
  if (state.onlyActive && !isActive(state, f)) return false;
  return true;
}

export function visibleTownIds(state: AppState) {
  const out: TownId[] = [];
  for (const f of state.factories) if (isVisible(state, f)) out.push(townIdOf(f));
  return out;
}

function repoOverall(state: AppState, f: Factory, pf: Factory, epochMs: number | null) {
  if (activeExpsFor(state, f, epochMs).length || workingExternalFor(state, f, epochMs).length) return ['working', 'ok'];
  if (epochMs == null && pf.diff && pf.diff.files) return [pf.diff.branch || 'modified', 'beam'];
  return [pf.branch || 'repo', 'idle'];
}

export function overall(state: AppState, f: Factory, epochMs: number | null = null) {
  if (f.error) return ['error', 'bad'];
  const pf = projectFactoryAt(f, epochMs);
  if (isRepo(pf)) return repoOverall(state, f, pf, epochMs);
  if (pf.stalled) return ['stalled', 'bad'];
  if (pf.paused) return ['paused', 'warn'];
  if (working(state, pf, epochMs) || hasRunningOperation(pf)) return ['working', 'ok'];
  if (pf.lastRunFailed) return ['failed', 'bad'];
  return ['idle', 'idle'];
}

export function computeDepths(factories: Factory[]) {
  const towns = factories.map(townIdOf).sort();
  const memo = new Map<TownId, number>();
  const visiting = new Set<TownId>();
  const depthOf = (townId: TownId): number => {
    if (memo.has(townId)) return memo.get(townId)!;
    if (visiting.has(townId)) return 0;
    visiting.add(townId);
    const f = factoryById(factories, townId);
    const targets = (f.targets || []).map(attachedTo => attachedTownId(factories, { attachedTo }))
      .filter(id => id !== '' && id !== townId).sort();
    const depth = targets.length ? 1 + Math.max(...targets.map(depthOf)) : (isMeta(f) ? 1 : 0);
    visiting.delete(townId);
    memo.set(townId, depth);
    return depth;
  };
  return new Map(towns.map(id => [id, depthOf(id)]));
}

export { attachedTownId } from './repository-bindings.js';
export { activeRelationFocus } from './road-focus.js';
