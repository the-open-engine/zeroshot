import { townIdOf, type TownId, factoryById, attachedTownId } from './repository-bindings.js';
import type { Expedition, ExternalAgent, Factory } from './factory-types.js';
import type { AppState } from './world-types.js';
import { parseTsMs } from './time.js';

const DAY = 86_400_000;

function latest(...times: (number | null | undefined)[]) {
  return Math.max(0, ...times.map(t => t ?? 0));
}

function agentWork(agent: ExternalAgent, observed: number, working: boolean) {
  if (working && agent.state === 'working') return observed;
  const last = parseTsMs(agent.lastActive);
  if (last != null) return last;
  const spanEnd = (agent.spans || []).reduce((end, span) => latest(end, span[1]), 0);
  return spanEnd || latest(agent.endedMs, parseTsMs(agent.endedAt), agent.startedMs, parseTsMs(agent.startedAt || agent.started));
}

interface RunTimes {
  started?: string | null;
  ended?: string | null;
  endedAt?: string;
  startedMs?: number | null;
  endedMs?: number | null;
}

function runWork(run: RunTimes) {
  return latest(run.endedMs, parseTsMs(run.endedAt || run.ended), run.startedMs, parseTsMs(run.started));
}

function factoryWork(factory: Factory, observed: number) {
  if (factory.lanes?.some(lane => lane.state === 'running')) return observed;
  return (factory.runTimeline || []).reduce((last, run) => Math.max(last, runWork(run)), 0);
}

function factoryWorkKey(factory: Pick<Factory, 'factory' | 'repoId' | 'repoRoot'>) {
  if (factory.repoId) return factory.repoRoot ? `${factory.repoId}\0${factory.repoRoot}` : factory.repoId;
  return factory.repoRoot || factory.factory;
}

function countFactoryNames(factories: Factory[]) {
  const counts = new Map<string, number>();
  for (const f of factories) counts.set(f.factory, (counts.get(f.factory) || 0) + 1);
  return counts;
}

function uniqueRootIndex(factories: Factory[]) {
  const roots = new Map<string, TownId>();
  for (const f of factories) {
    const townId = townIdOf(f);
    if (!f.repoRoot) continue;
    roots.set(f.repoRoot, roots.has(f.repoRoot) ? '' : townId);
  }
  return roots;
}

function resolveSessionFactory(
  factories: Factory[],
  roots: Map<string, TownId>,
  session: ExternalAgent | Expedition,
) {
  const bound = attachedTownId(factories, session);
  if (bound) return bound;
  const byRoot = session.repoRoot ? roots.get(session.repoRoot) : undefined;
  return byRoot ?? '';
}

interface WorkIndexContext {
  index: Map<string, number>;
  factories: Factory[];
  names: Map<string, number>;
  roots: Map<string, TownId>;
  observed: number;
}

function recordKey(index: Map<string, number>, key: string | undefined, time: number, observed: number) {
  if (key && time > (index.get(key) || 0) && time <= observed) index.set(key, time);
}

function recordFactoryWork(ctx: WorkIndexContext, townId: TownId, time: number) {
  const f = factoryById(ctx.factories, townId);
  recordKey(ctx.index, factoryWorkKey(f), time, ctx.observed);
  if (ctx.names.get(f.factory) === 1) recordKey(ctx.index, f.factory, time, ctx.observed);
}

function recordSessionWork(ctx: WorkIndexContext, session: ExternalAgent | Expedition, time: number) {
  const townId = resolveSessionFactory(ctx.factories, ctx.roots, session);
  if (townId !== '') {
    recordFactoryWork(ctx, townId, time);
    return;
  }
  const fallback = session.attachedTo || session.repoRoot || ('run' in session ? session.run : undefined);
  recordKey(ctx.index, fallback, time, ctx.observed);
}

/** Index once per snapshot. Looking up a village never scans a machine's session history. */
export function indexRecentWork(state: AppState) {
  const observed = parseTsMs(state.lastAt) ?? Date.now();
  const ctx: WorkIndexContext = {
    index: new Map<string, number>(),
    factories: state.factories,
    names: countFactoryNames(state.factories),
    roots: uniqueRootIndex(state.factories),
    observed,
  };
  for (const agent of state.externalAgentTimeline) recordSessionWork(ctx, agent, agentWork(agent, observed, false));
  for (const agent of state.externalAgents) recordSessionWork(ctx, agent, agentWork(agent, observed, true));
  for (const run of state.expeditionTimeline) recordSessionWork(ctx, run, runWork(run));
  for (const run of state.expeditions) recordSessionWork(ctx, run, observed);
  for (const factory of state.factories) {
    const townId = townIdOf(factory);
    recordFactoryWork(ctx, townId, parseTsMs(factory.lastAgentActivityAt) ?? 0);
    recordFactoryWork(ctx, townId, factoryWork(factory, observed));
  }
  return ctx.index;
}

export function lastWorkAt(state: AppState, target: Factory | string) {
  if (typeof target === 'string') return state.lastWorkByRepo.get(target);
  const direct = state.lastWorkByRepo.get(factoryWorkKey(target));
  if (direct !== undefined) return direct;
  const uniqueName = state.factories.filter(f => f.factory === target.factory).length <= 1;
  return uniqueName ? state.lastWorkByRepo.get(target.factory) : undefined;
}

export function workedInLastDay(state: AppState, target: Factory | string, now = Date.now()) {
  const last = lastWorkAt(state, target);
  return last !== undefined && last >= now - DAY && last <= now;
}

export function passesWorkFilter(state: AppState, target: Factory | string) {
  return !state.onlyWorked24h || workedInLastDay(state, target);
}
