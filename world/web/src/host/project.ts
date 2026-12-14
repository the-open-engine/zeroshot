import type { Expedition, Factory, GraphProfile, RunDetails, RunExecution } from '../generated/snapshot.js';
import { activity, observations } from './observations.js';
import { hostedFields } from './status.js';
import type { HostSnapshot, WorldData, WorldProfile, WorldRepository, WorldRun } from './model.js';

export function unique<T>(items: readonly T[], id: (item: T) => string) {
  const index = new Map<string, T>();
  for (const item of items) {
    const key = id(item);
    if (!key?.trim() || index.has(key)) throw new Error('Empty or duplicate World ID');
    index.set(key, item);
  }
  return index;
}

export function timestamp(value: string) {
  const time = Date.parse(value);
  if (!Number.isFinite(time)) throw new Error('Invalid World timestamp');
  return time;
}

function projectProfile(profile: WorldProfile): GraphProfile {
  const { factoryId, name, graphId } = profile;
  const nodes = unique(profile.nodes, node => node.name);
  if (!nodes.size || !graphId) throw new Error('Missing World graph definition');
  return {
    name, graphId, factoryId, canStart: false,
    nodes: profile.nodes.map(({ name, kind, stage, model }) => ({ name, kind, stage, model })),
    edges: profile.edges.map(({ from, to, loop }) => {
      if (!nodes.has(from) || !nodes.has(to)) throw new Error('Unknown World graph node');
      return { from, to, loop };
    }),
  };
}

export function projectRepository(repo: WorldRepository): Factory {
  const profiles = unique(repo.profiles ?? [], p => p.factoryId);
  return {
    repoId: repo.id, factory: repo.name, kind: 'repo', checkoutRoot: null, canChat: false,
    canStart: false, graphProfiles: Array.from(profiles.values(), projectProfile),
  };
}

function execution(row: RunExecution): RunExecution {
  const { id, node, instance, attempt, state, mapIndices, startedAt, endedAt, outcome } = row;
  return { id, node, instance, attempt, state, mapIndices: mapIndices?.slice(), startedAt, endedAt,
    outcome: outcome && { status: outcome.status, signals: outcome.signals && { ...outcome.signals } } };
}

function runDetails(run: WorldRun, observed: number, profile?: GraphProfile): RunDetails {
  const current = activity(run, observed);
  const executions = run.history?.executions ?? [];
  unique(executions, e => e.id);
  const details: RunDetails = {
    factoryId: run.factoryId, graphId: run.graphId ?? profile?.graphId,
    source: 'hosted', phase: run.phase, active: current.active,
    observations: observations(run, current),
    waitingReason: current.waitingReason, suspensionReason: current.suspensionReason,
    hasRequest: run.hasRequest === true, allowedActions: [],
    nodes: profile?.nodes ?? [], executions: executions.map(execution),
    complete: run.history?.complete ?? false,
  };
  if (run.phase === 'finished') {
    details.endedAt = timestamp(run.endedAt);
    details.result = { status: run.result, reason: run.reason };
    if (run.pullRequestUrl) details.delivery = { pullRequestUrl: run.pullRequestUrl };
  }
  return details;
}

export function projectRun(run: WorldRun, repo: Factory, observed: number): Expedition {
  const profile = repo.graphProfiles?.find(p => p.factoryId === run.factoryId);
  const compatible = !run.graphId || run.graphId === profile?.graphId;
  const details = runDetails(run, observed, compatible ? profile : undefined);
  const startedMs = timestamp(run.startedAt);
  const end = details.endedAt ?? observed;
  if (end < startedMs || end > observed) throw new Error('Invalid World run interval');
  return {
    run: run.id, title: run.title, repoId: repo.repoId, repoName: repo.factory, checkoutRoot: null,
    ...hostedFields(details), started: run.startedAt, startedMs,
    endedAt: run.phase === 'finished' ? run.endedAt : undefined,
    runDetails: details, steering: { canSend: false, canStop: false },
  };
}

/** A replacement view. Never copy the host's raw records, credentials, paths or prompts. */
export function toWorldSnapshot(data: WorldData): HostSnapshot {
  const observed = timestamp(data.at);
  if (data.revision !== undefined) checkRevision(data.revision);
  const repositories = unique(data.repositories.map(projectRepository), r => r.repoId!);
  const runs = unique(data.runs, r => r.id);
  const expeditionTimeline = Array.from(runs.values(), run => {
    const repo = repositories.get(run.repositoryId);
    if (!repo) throw new Error('Unknown World repository');
    return projectRun(run, repo, observed);
  });
  return {
    schemaVersion: 1, hostRevision: data.revision, at: data.at, factories: [...repositories.values()],
    expeditions: expeditionTimeline.filter(e => e.endedMs == null), expeditionTimeline,
    externalAgents: [], externalAgentTimeline: [], relations: [],
    host: { localActions: false, chat: false, village: false },
  };
}

export function checkRevision(value: number) {
  if (!Number.isSafeInteger(value) || value < 0) throw new Error('Invalid World revision');
}
