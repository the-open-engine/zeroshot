/** Pure Zeroshot stage-pip and expedition-graph projections shared by canvas and HUD. */
import type { CrewMember, Lane, StepSpan } from './activity-types.js';
import { modelHarnessColor } from './harness-catalog';
import type { Expedition } from './factory-types.js';
import type { Site } from './layout/types.js';
import { crewOf, stageGroups } from './math.js';
import { runIteration, runNodeRejected, runNodeState, runRepairing } from './run-details.js';

export type StagePipKind = 'worker' | 'verifier';
export type StagePipStatus = 'done' | 'active' | 'pending' | 'quiet' | 'rejected';

export interface StagePip {
  kind: StagePipKind;
  status: StagePipStatus;
  harnessColor?: string;
}

export interface StageSummary {
  pips: StagePip[];
  progress: number;
  stageIndex: number;
  stageCount: number;
  loopIter: number;
  repairing: boolean;
  isQuiet: boolean;
}

const VERIFIER_RE = /(?:^|[_-])(?:review|reviewer|verify|verifier|audit|check|qa|validat)/i;
export function memberHarnessColor(member: Pick<CrewMember, 'model' | 'kind'> | undefined): string | null {
  if (!member || member.kind === 'script' || !member.model) return null;
  return modelHarnessColor(member.model);
}

export function isVerifierStep(member: Pick<CrewMember, 'step' | 'graphKind'> | undefined): boolean {
  if (!member) return false;
  return member.graphKind === 'verifier' || VERIFIER_RE.test(member.step || '');
}

function hasQuietStall(subject: { health?: { kind: string }[] } | undefined) {
  return Boolean(subject?.health?.some(h => h.kind === 'quiet-stall'));
}

function groupPip(items: { m: CrewMember }[], idx: number, ctx: { activeStage: number; visited: Set<string>; isQuiet: boolean }): StagePip {
  const active = items.some(({ m }) => m.active);
  const visited = items.length > 0 && items.every(({ m }) => ctx.visited.has(m.step));
  const status: StagePipStatus = active
    ? (ctx.isQuiet ? 'quiet' : 'active')
    : (visited || idx < ctx.activeStage ? 'done' : 'pending');
  const kind: StagePipKind = items.some(({ m }) => isVerifierStep(m)) ? 'verifier' : 'worker';
  const harnessColor = items.map(({ m }) => memberHarnessColor(m)).find(Boolean) || undefined;
  return { kind, status, harnessColor };
}

export function siteStageSummary(site: Site): StageSummary {
  const members = crewOf(site.l);
  const groups = stageGroups(members);
  const isQuiet = Boolean(site.isQuiet || hasQuietStall(site.l));
  const loopIter = site.loopIter || 0;
  const visited = new Set(site.l.checkpoints?.visited || []);
  const pips = groups.length
    ? groups.map((g, idx) => groupPip(g.items, idx, { activeStage: site.activeStage, visited, isQuiet }))
    : [{ kind: (site.isVerifier ? 'verifier' : 'worker') as StagePipKind, status: (isQuiet ? 'quiet' : 'active') as StagePipStatus }];
  const stageCount = Math.max(1, pips.length);
  const activeIdx = pips.findIndex(p => p.status === 'active' || p.status === 'quiet');
  const stageIndex = activeIdx >= 0 ? activeIdx : Math.min(stageCount - 1, Math.max(0, site.activeStage));
  return {
    pips,
    progress: site.progress,
    stageIndex,
    stageCount,
    loopIter,
    repairing: loopIter >= 2 && !isQuiet,
    isQuiet,
  };
}

function stepSpanNames(steps: StepSpan[] | undefined) {
  const seen = new Map<string, { visits: number; done: boolean; active: boolean }>();
  for (const span of steps || []) {
    if (!Array.isArray(span) || !span[0]) continue;
    const prev = seen.get(span[0]) || { visits: 0, done: false, active: false };
    prev.visits += 1;
    if (span[2] != null) prev.done = true;
    else prev.active = true;
    seen.set(span[0], prev);
  }
  return seen;
}

export function expeditionCrewMembers(e: Expedition): CrewMember[] {
  if (e.runDetails?.nodes.length) {
    const details = e.runDetails;
    return details.nodes.map(n => ({
      step: n.name, stage: n.stage, graphKind: n.kind === 'verifier' ? 'verifier' : 'worker',
      model: n.model, active: runNodeState(details, n.name) === 'running',
    }));
  }
  if (e.crew?.length) return e.crew;
  const activeSteps = new Set<string>();
  for (const ex of e.executions || []) if (ex.step) activeSteps.add(ex.step);
  if (e.step) activeSteps.add(e.step);
  const spanMap = stepSpanNames(e.steps);
  const ordered: string[] = [...spanMap.keys()];
  for (const name of activeSteps) if (!spanMap.has(name)) ordered.push(name);
  if (!ordered.length) return [];
  return ordered.map((step, idx) => ({
    step,
    stage: idx,
    graphKind: isVerifierStep({ step }) ? 'verifier' : 'worker',
    active: activeSteps.has(step) || Boolean(spanMap.get(step)?.active),
  }));
}

function expeditionHistoryProgress(e: Expedition) {
  const spanMap = stepSpanNames(e.steps);
  const visited = e.runDetails
    ? e.runDetails.nodes.filter(n => runNodeState(e.runDetails!, n.name) === 'completed').map(n => n.name)
    : [...spanMap.entries()].filter(([, v]) => v.done && !v.active).map(([k]) => k);
  const maxVisits = e.runDetails ? runIteration(e.runDetails) : Math.max(0, ...[...spanMap.values()].map(v => v.visits));
  return { visited, maxVisits };
}

export function expeditionRejectedNames(e: Expedition) {
  return new Set(e.runDetails?.nodes.filter(n => runNodeRejected(e.runDetails!, n.name)).map(n => n.name));
}

export function expeditionStageSummary(e: Expedition): StageSummary {
  const members = expeditionCrewMembers(e);
  const groups = stageGroups(members);
  const isQuiet = hasQuietStall(e);
  const history = expeditionHistoryProgress(e);
  const visited = new Set(history.visited);
  const retryHealth = Boolean(e.health?.some(h => h.kind === 'retry-looping'));
  const loopIter = e.runDetails ? history.maxVisits : Math.max(history.maxVisits, retryHealth ? 2 : 0);
  const activeStage = Math.max(0, groups.findIndex(g => g.items.some(({ m }) => m.active)));
  const pips = groups.length
    ? groups.map((g, idx) => expeditionPip(e, g.items, idx, { activeStage, visited, isQuiet }))
    : [{ kind: (isVerifierStep({ step: e.step || '' }) ? 'verifier' : 'worker') as StagePipKind, status: (isQuiet ? 'quiet' : 'active') as StagePipStatus }];
  const stageCount = Math.max(1, pips.length);
  const doneCount = pips.filter(p => p.status === 'done').length;
  const activeCount = pips.filter(p => p.status === 'active' || p.status === 'quiet').length;
  const progress = Math.max(0.12, Math.min(0.96, (doneCount + activeCount * 0.5) / stageCount));
  return {
    pips,
    progress,
    stageIndex: Math.min(stageCount - 1, activeStage),
    stageCount,
    loopIter,
    repairing: !isQuiet && (e.runDetails ? runRepairing(e.runDetails) : loopIter >= 2),
    isQuiet,
  };
}

function expeditionPip(e: Expedition, items: { m: CrewMember }[], idx: number, ctx: { activeStage: number; visited: Set<string>; isQuiet: boolean }): StagePip {
  const pip = groupPip(items, idx, { ...ctx, activeStage: e.runDetails ? -1 : ctx.activeStage });
  const rejected = e.runDetails && items.some(({ m }) => runNodeRejected(e.runDetails!, m.step));
  return rejected && pip.status === 'done' ? { ...pip, status: 'rejected' } : pip;
}

export function visibleExpeditionCrew(e: Expedition, max = 3) {
  const members = expeditionCrewMembers(e);
  const shown = (members.length ? members : [{ step: e.step || 'run', graphKind: 'worker', active: true }]).slice(0, max);
  return shown.map(member => ({ member, verifier: isVerifierStep(member), harnessColor: memberHarnessColor(member) }));
}

export function expeditionAsLane(e: Expedition): Lane | null {
  const crew = expeditionCrewMembers(e);
  if (!crew.length) return null;
  const { visited, maxVisits } = expeditionHistoryProgress(e);
  return {
    lane: e.repoName || 'run',
    run: e.run,
    title: e.title,
    state: 'running',
    started: e.started,
    step: e.step,
    crew,
    recent: e.recent,
    health: e.health,
    checkpoints: { visited, loopIteration: maxVisits >= 2 ? maxVisits : 0 },
  };
}
