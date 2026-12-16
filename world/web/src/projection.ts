import { isFailedOperationState } from './activity-types.js';
/** Pure state-at-epoch replay projection (`Live = stateAt(t = now)`). */
import type { Category, Change, CrewMember, Job, Lane, Run, StepSpan, WorkItem, Workflow } from './activity-types.js';
import { folderPlots, type Expedition, type Factory, type Folder, type Frame } from './factory-types.js';
import type { FactoryFrame, FolderMetrics } from './layout/types.js';
import type { AppState } from './world-types.js';
export { externalAgentsAt } from './projection-agents.js';
import { extractStepSpans, projCache, timelineMs } from './projection-index.js';
import { parseTsMs } from './time.js';
import { hostedFields } from './host/status.js';
import { projectRunDetails } from './run-details.js';

interface StepAccumulator { active: Map<string, number>; seen: Map<string, number>; counts: Map<string, number>; lastMs: number; lastStep: string | null }
function applyStepSpan(item: StepSpan | string, epochMs: number, acc: StepAccumulator) {
  if (!Array.isArray(item)) return;
  const [node, stMs, enMs] = item;
  if (stMs == null || stMs > epochMs) return;
  acc.counts.set(node, (acc.counts.get(node) || 0) + 1);
  if (stMs >= acc.lastMs) { acc.lastMs = stMs; acc.lastStep = node; }
  acc.seen.set(node, Math.max(acc.seen.get(node) || 0, stMs));
  if (enMs == null || epochMs < enMs) acc.active.set(node, stMs);
}

export function stepsStateAt(steps: StepSpan[] | string[] | undefined, epochMs: number) {
  const acc: StepAccumulator = { active: new Map(), seen: new Map(), counts: new Map(), lastStep: null, lastMs: -1 };
  for (const item of steps || []) applyStepSpan(item, epochMs, acc);
  let maxRep = 0;
  acc.counts.forEach(v => { if (v > maxRep) maxRep = v; });
  return { active: acc.active, seen: acc.seen, lastStep: acc.lastStep, loopIter: Math.max(0, maxRep - 1) };
}

function buildExtraCrew(membersSrc: CrewMember[], seenKeys: Iterable<string>) {
  const crewNames = new Set(membersSrc.map(m => m.step));
  const extras = [];
  let nextStage = membersSrc.reduce((mx, m, idx) => Math.max(mx, m.stage != null ? m.stage : idx), -1) + 1;
  for (const node of seenKeys) {
    if (!crewNames.has(node)) {
      crewNames.add(node);
      extras.push({ step: node, kind: 'agent', model: '', parallel: null, stage: nextStage++ });
    }
  }
  return extras;
}

function projectCrewMember(m: CrewMember, st: ReturnType<typeof stepsStateAt>, liveMatch: Lane | null, activeRun: Run) {
  const actMs = st.active.get(m.step);
  const seenMs = st.seen.get(m.step);
  const liveM = liveMatch ? (liveMatch.crew || []).find(cm => cm.step === m.step) : null;
  const fallbackFolder = (activeRun.folders || [])[0] || null;
  return {
    ...m,
    active: actMs != null,
    started: actMs != null ? new Date(actMs).toISOString() : null,
    lastSeen: seenMs != null ? new Date(seenMs).toISOString() : null,
    folder: liveM ? liveM.folder : fallbackFolder,
    recent: liveM ? (liveM.recent || []) : [],
  };
}

function projectActiveLane(base: Lane, activeRun: Run, membersSrc: CrewMember[], epochMs: number) {
  const st = stepsStateAt(activeRun.steps, epochMs);
  const liveMatch = base.run === activeRun.id ? base : null;
  const crew = [...membersSrc, ...buildExtraCrew(membersSrc, st.seen.keys())]
    .map(m => projectCrewMember(m, st, liveMatch, activeRun));
  const activeList = [...st.active.keys()];
  const hasFolders = activeRun.folders && activeRun.folders.length;
  const diff = (liveMatch && liveMatch.diff) || (hasFolders ? { folders: activeRun.folders } : null);
  return {
    ...base,
    state: 'running',
    run: activeRun.id,
    title: activeRun.title,
    started: activeRun.started,
    ended: activeRun.ended,
    step: activeList.join(' + ') || st.lastStep || 'running',
    job: { title: activeRun.jobTitle || activeRun.title, category: activeRun.category, kind: activeRun.category },
    diff,
    checkpoints: { loopIteration: st.loopIter },
    crew,
    _replayedRun: activeRun,
  };
}

const FAIL_OUTCOMES = new Set(['failed', 'error', 'errored']);

function latestStartedRun(laneRuns: Run[], epochMs: number) {
  let prev = null;
  for (const r of laneRuns) {
    if (r.startedMs != null && r.startedMs <= epochMs) prev = r;
  }
  return prev;
}

function projectIdleLane(base: Lane, laneRuns: Run[], membersSrc: CrewMember[], epochMs: number) {
  const prevRun = latestStartedRun(laneRuns, epochMs);
  const failed = Boolean(prevRun?.outcome && FAIL_OUTCOMES.has(prevRun.outcome));
  const crew = membersSrc.map(m => ({ ...m, active: false, started: null, recent: [] }));
  return {
    ...base,
    state: failed ? 'failed' : 'idle',
    run: prevRun ? prevRun.id : null,
    title: prevRun ? prevRun.title : null,
    started: prevRun ? prevRun.started : null,
    step: null,
    job: null,
    diff: null,
    checkpoints: null,
    crew,
  };
}

function defaultBaseLanes(f: Factory): Lane[] {
  if (f.lanes && f.lanes.length) return f.lanes;
  if (f.runTimeline && f.runTimeline.length) {
    return [{ lane: f.runTimeline[0].lane || 'A', state: 'idle', crew: f.roster || [] }];
  }
  return [];
}

function isRunActiveAt(r: Run, epochMs: number) {
  return r.startedMs != null && r.startedMs <= epochMs && (r.endedMs == null || epochMs < r.endedMs);
}

export function lanesAt(f: Factory, epochMs: number) {
  const baseLanes = defaultBaseLanes(f);
  if (!baseLanes.length) return [];
  const rosterBase = (f.roster && f.roster.length) ? f.roster : null;
  const runs = f.runTimeline || [];
  return baseLanes.map(base => {
    const laneRuns = runs.filter(r => !r.lane || r.lane === base.lane);
    const activeRun = laneRuns.find(r => isRunActiveAt(r, epochMs));
    const membersSrc = rosterBase || base.crew || [];
    return activeRun
      ? projectActiveLane(base, activeRun, membersSrc, epochMs)
      : projectIdleLane(base, laneRuns, membersSrc, epochMs);
  });
}

function projectWorkflowRun(r: Run, jobState: string, epochMs: number) {
  const spans = extractStepSpans(r);
  if (!spans) return r;
  const st = stepsStateAt(spans, epochMs);
  const rEndedMs = parseTsMs(r.ended);
  const ended = rEndedMs != null && rEndedMs <= epochMs;
  const rState = ended ? (r.outcome || r.state || 'succeeded') : jobState;
  const trail = spans
    .filter((item): item is [string, number, number | null] => item[1] != null && item[1] <= epochMs)
    .map(item => ({ step: item[0], at: item[1] }));
  return { ...r, state: rState, stepSpans: spans, steps: [...st.active.keys()], trail: trail.slice(-10) };
}

function jobStateAt(j: Job, epochMs: number) {
  if (j.finishedMs != null && j.finishedMs <= epochMs) return { state: j.state || 'succeeded', finished: j.finished };
  if (j.startedMs != null && j.startedMs <= epochMs) return { state: 'running', finished: null };
  return { state: 'queued', finished: null };
}

const ACTIVE_JOB_STATES = new Set(['running', 'launching', 'queued']);

function projectWorkflowGroup(grp: Workflow, epochMs: number) {
  const jobs = [];
  for (const j of grp.jobs || []) {
    const startRef = j.scheduledMs != null ? j.scheduledMs : j.startedMs;
    if (startRef == null || startRef > epochMs) continue;
    const { state, finished } = jobStateAt(j, epochMs);
    const runs = (j.runs || []).map(r => projectWorkflowRun(r, state, epochMs));
    jobs.push({ ...j, state, finished, runs });
  }
  jobs.sort((a, b) => (b.startedMs || b.scheduledMs || 0) - (a.startedMs || a.scheduledMs || 0));
  const activeStates = jobs.filter(j => ACTIVE_JOB_STATES.has(j.state)).map(j => j.state);
  const lastState = jobs[0] ? jobs[0].state : 'idle';
  const grpState = ['running', 'launching', 'queued'].find(s => activeStates.includes(s))
    || (isFailedOperationState(lastState) ? lastState : 'idle');
  return { name: grp.name, state: grpState, active: activeStates.length, jobs };
}

export function workflowsAt(f: Factory, epochMs: number) {
  const groups = (f.operations && f.operations.workflows) || [];
  return groups.map(grp => projectWorkflowGroup(grp, epochMs));
}

function computeStall(rows: WorkItem[], stallConfig: Factory['stallConfig'], epochMs: number) {
  if (!stallConfig || stallConfig.hours <= 0 || stallConfig.minJobs <= 0) return null;
  const sinceMs = epochMs - stallConfig.hours * 3600000;
  const recent = rows.filter(r => r.atMs! >= sinceMs);
  if (recent.length >= stallConfig.minJobs && !recent.some(r => r.delivered)) {
    return `${recent.length} jobs in ${stallConfig.hours}h delivered nothing`;
  }
  return null;
}

function tallyCategory(catMap: Map<string, Category>, r: WorkItem) {
  if (!r.category) return;
  let b = catMap.get(r.category);
  if (!b) { b = { name: r.category, total: 0, delivered: 0, bad: 0 }; catMap.set(r.category, b); }
  b.total++;
  if (r.delivered) b.delivered++;
  if (r.bad) b.bad++;
}

export function ledgerAt(f: Factory, epochMs: number) {
  const rows = [];
  const catMap = new Map<string, Category>();
  let deliveredTotal = 0;
  let jobs24 = 0;
  let del24 = 0;
  let lastDelivery = null;
  const win24 = epochMs - 86400000;
  for (const r of f.ledgerTimeline || []) {
    if (r.atMs == null || r.atMs > epochMs) break;
    rows.push(r);
    if (r.delivered) { deliveredTotal++; lastDelivery = r.at; }
    if (r.atMs >= win24) { jobs24++; if (r.delivered) del24++; }
    tallyCategory(catMap, r);
  }
  const categories = [...catMap.values()].sort((a, b) => (b.total - a.total) || a.name.localeCompare(b.name));
  return {
    history: rows.slice(-24).reverse(),
    historyTotal: rows.length,
    deliveredTotal,
    categories,
    jobsLast24h: jobs24,
    deliveredLast24h: del24,
    lastDelivery,
    stalled: computeStall(rows, f.stallConfig, epochMs),
  };
}

function projectChangeRow(c: Change, epochMs: number) {
  const pending = c.resolvedMs == null || epochMs < c.resolvedMs;
  const status = pending ? 'pending' : (c.status || 'kept');
  return {
    pending,
    status,
    entry: { proposal: c.proposal, status, at: pending ? c.appliedAt : (c.resolvedAt || c.appliedAt), reason: c.reason },
  };
}

export function changesAt(f: Factory, epochMs: number) {
  const list = [];
  let keptChanges = 0;
  let changeUnderEvaluation = null;
  for (const c of f.changeTimeline || []) {
    if (c.appliedMs == null || c.appliedMs > epochMs) continue;
    const row = projectChangeRow(c, epochMs);
    if (row.pending) changeUnderEvaluation = c.proposal;
    if (row.status === 'kept') keptChanges++;
    list.push(row.entry);
  }
  list.reverse();
  return { changes: list.slice(0, 8), keptChanges, changeUnderEvaluation };
}

function activeIssueNumbers(lanes: Lane[]) {
  const nums = new Set<number>();
  for (const l of lanes || []) {
    if (l.state !== 'running') continue;
    const m = String((l.job && l.job.title) || l.title || '').match(/#(\d+)\b/);
    if (m) nums.add(Number(m[1]));
  }
  return nums;
}

function intervalsActiveAt(list: WorkItem[] | undefined, epochMs: number, excludeNums: Set<number> | null = null) {
  const out = [];
  for (const item of list || []) {
    if (item.createdMs != null && item.createdMs > epochMs) continue;
    if (item.closedMs != null && epochMs >= item.closedMs) continue;
    if (excludeNums && item.number != null && excludeNums.has(Number(item.number))) continue;
    out.push(item);
  }
  return out;
}

export function projectFactoryAt(f: Factory, epochMs: number | null): Factory {
  if (!f || f.error || epochMs == null) return f;
  if (f._projectedEpochMs === epochMs) return f;
  const cached = projCache.get(f);
  if (cached && cached.epochMs === epochMs) return cached.pf;
  const lanes = lanesAt(f, epochMs);
  const ops = f.operations ? { ...f.operations, workflows: workflowsAt(f, epochMs) } : null;
  const led = ledgerAt(f, epochMs);
  const chg = changesAt(f, epochMs);
  const activeNums = activeIssueNumbers(lanes);
  const waiting = f.workSource === 'issues' ? intervalsActiveAt(f.queueTimeline, epochMs, activeNums) : null;
  const anyRunning = lanes.some(l => l.state === 'running');
  const pf = {
    ...f,
    lanes,
    operations: ops,
    ...led,
    ...chg,
    waiting,
    epics: intervalsActiveAt(f.epicTimeline, epochMs),
    ownerAlerts: intervalsActiveAt(f.alertTimeline, epochMs),
    lastRunFailed: !anyRunning && lanes.some(l => l.state === 'failed'),
    paused: false,
    diff: null,
    _projectedEpochMs: epochMs,
  };
  projCache.set(f, { epochMs, pf });
  return pf;
}

function visibleRunAt(e: Expedition, epochMs: number) {
  const end = e.endedMs ?? e.runDetails?.endedAt;
  if (end == null || end <= epochMs) return e;
  return { ...e, ended: undefined, endedAt: undefined, endedMs: undefined, outcome: undefined, state: 'running' };
}

/** Project selected run evidence at the playhead, independently of marker exposure. */
export function projectExpedition(e: Expedition, epochMs: number) {
  const runDetails = projectRunDetails(e.runDetails, epochMs);
  if (runDetails?.source === 'hosted') {
    return { ...e, ...hostedFields(runDetails), runDetails, prUrl: undefined, recent: [],
      endedAt: runDetails.endedAt == null ? undefined : e.endedAt };
  }
  // History includes node intervals missed between live polls; observed steps may be incomplete.
  const recorded = runDetails?.executions.length ? runDetails.executions : null;
  const st = stepsStateAt(e.steps, epochMs);
  const active = recorded
    ? recorded.filter(row => row.state === 'running').map(row => [row.node, row.startedAt!] as const)
    : [...st.active];
  const firstActMs = active.length ? Math.min(...active.map(([, started]) => started)) : null;
  return {
    ...visibleRunAt(e, epochMs),
    runDetails,
    prUrl: undefined,
    step: [...new Set(active.map(([name]) => name))].join(' + ') || (recorded ? null : st.lastStep) || 'running',
    stepStarted: firstActMs != null ? new Date(firstActMs).toISOString() : e.started,
    recent: [],
  };
}

/** A selected inspector remains useful after its marker leaves the active interval. */
export function selectedExpeditionAt(state: AppState, selected: Expedition, epochMs: number | null) {
  const retained = state.expeditionTimeline?.find(item => item.run === selected.run);
  const latest = state.expeditions.find(item => item.run === selected.run) || retained || selected;
  return epochMs == null ? latest : projectExpedition(retained || latest, epochMs);
}

/** A run counts as going on from its start until `exposureMs` after its end; replay outside a recording has no exposure. */
function runningAt(e: Expedition, epochMs: number, exposureMs: number) {
  if (e.startedMs == null || e.startedMs > epochMs) return false;
  return e.endedMs == null || epochMs - exposureMs < e.endedMs;
}

export function expeditionsAt(state: AppState, epochMs: number | null) {
  if (epochMs == null) return state.expeditions || [];
  const exposureMs = state.tlExposureMs || 0;
  // A run that finished inside the exposure is shown as it was just before it ended.
  return (state.expeditionTimeline || [])
    .filter(e => runningAt(e, epochMs, exposureMs))
    .map(e => projectExpedition(e, e.endedMs != null ? Math.min(epochMs, e.endedMs - 1) : epochMs));
}

function folderVal(frame: Frame | null, key: 'folders' | 'folderLoc' | 'folderFiles', name: string, fallback = 0) {
  const bag = frame && frame[key];
  return bag && Object.hasOwn(bag, name) ? bag[name] : fallback;
}

/** An empty file still makes a plot. Only older snapshots infer presence from activity. */
function folderAtFrame(fl: Folder, frames: Frames) {
  const { cur, prev } = frames;
  const c = folderVal(cur, 'folders', fl.name, 0);
  const loc = folderVal(cur, 'folderLoc', fl.name, 0);
  const files = folderVal(cur, 'folderFiles', fl.name);
  if (cur.folderFiles ? files <= 0 : c <= 0 && loc <= 0) return null;
  const prevC = folderVal(prev, 'folders', fl.name, 0);
  const prevLoc = folderVal(prev, 'folderLoc', fl.name, 0);
  const ratio = fl.loc ? loc / fl.loc : (fl.commits ? c / fl.commits : 1);
  return {
    loc: Math.round(loc),
    commits: Math.round(c),
    files: files || Math.max(1, Math.round((fl.files || 1) * ratio)),
    fresh: c > prevC || loc > prevLoc,
  };
}

interface Frames { cur: Frame; prev: Frame }
function liveFactoryState(f: Factory, liveTotal: number, liveLoc: number) {
  const map: Record<string, FolderMetrics> = {};
  for (const fl of f.folders || []) {
    map[fl.name] = {
      loc: fl.loc || 0,
      commits: fl.commits || fl.commits7d || 0,
      files: fl.files || 1,
      fresh: (fl.commits7d || 0) > 0,
    };
  }
  return { founded: true, totalCommits: liveTotal, totalLoc: liveLoc, keptChanges: f.keptChanges || 0, folders: map };
}

function frameIndexAt(ms: number[], epochMs: number) {
  let idx = 0;
  for (let i = 1; i < ms.length; i++) {
    if (ms[i] <= epochMs) idx = i;
    else break;
  }
  return idx;
}

function keptChangesAt(f: Factory, epochMs: number, totalCommits: number, liveTotal: number) {
  if (f.changeTimeline && f.changeTimeline.length) return changesAt(f, epochMs).keptChanges;
  const frac = liveTotal ? totalCommits / liveTotal : 0;
  return Math.round((f.keptChanges || 0) * frac);
}

function foldersAtFrame(folders: Folder[] | undefined, frames: Frames) {
  const map: Record<string, FolderMetrics> = {};
  for (const fl of folders || []) {
    const entry = folderAtFrame(fl, frames);
    if (entry) map[fl.name] = entry;
  }
  return map;
}

function foundingFrame(founded: boolean): FactoryFrame {
  return { founded, totalCommits: founded ? 1 : 0, totalLoc: 0, keptChanges: 0, folders: {} };
}

export function factoryStateAt(f: Factory, epochMs: number | null): FactoryFrame {
  const st = f.settlement;
  const liveTotal = st?.totalCommits || 0;
  const liveLoc = st?.totalLoc || 0;
  if (epochMs == null) return liveFactoryState(f, liveTotal, liveLoc);
  if (!st?.timeline?.length) {
    const first = parseTsMs(st?.firstAt);
    if (first != null && epochMs < first) return foundingFrame(false);
    return liveFactoryState(f, liveTotal, liveLoc);
  }
  const tl = st.timeline;
  const ms = timelineMs(tl)!;
  if (epochMs < ms[0]) {
    const first = parseTsMs(st.firstAt);
    return foundingFrame(first != null && first <= epochMs);
  }
  const idx = frameIndexAt(ms, epochMs);
  // A town is as its latest commit left it. Spread between commits, its size changed while nobody committed, and
  // every street out of it crept with it until one came out a different way.
  const frames = { cur: tl[idx], prev: tl[Math.max(0, idx - 3)] };
  const totals = { totalCommits: frames.cur.total, totalLoc: frames.cur.totalLoc ?? liveLoc };
  return {
    founded: true,
    totalCommits: totals.totalCommits,
    totalLoc: totals.totalLoc,
    keptChanges: keptChangesAt(f, epochMs, totals.totalCommits, liveTotal),
    folders: foldersAtFrame(folderPlots(f), frames),
  };
}
