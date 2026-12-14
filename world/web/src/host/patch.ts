import type { Expedition, Factory, RunDetails } from '../generated/snapshot.js';
import type { HostSnapshot, WorldPatch } from './model.js';
import { appendObservations } from './observations.js';
import { checkRevision, projectRepository, projectRun, timestamp, unique } from './project.js';

/** Only projected records cross the bridge. Histories stay at both ends until explicitly replaced. */
export interface WorldDelta {
  baseRevision: number;
  revision: number;
  at: string;
  repositories: Factory[];
  runs: Expedition[];
  removedRepositoryIds: string[];
  removedRunIds: string[];
  replaceHistory: string[];
  replaceTransitions: string[];
}

export function repoIndex(base: Map<string, Factory>, changes: Factory[], removed: string[]) {
  if (!changes.length && !removed.length) return base;
  const index = new Map(base);
  const updates = unique(changes, repo => repo.repoId!);
  for (const id of removed) {
    if (updates.has(id)) throw new Error('Conflicting World repository edits');
    index.delete(id);
  }
  for (const [id, repo] of updates) index.set(id, repo);
  return index;
}

export function projectPatch(base: Map<string, Factory>, patch: WorldPatch): WorldDelta {
  const at = timestamp(patch.at);
  const repositories = (patch.repositories ?? []).map(projectRepository);
  const removedRepositoryIds = [...(patch.removedRepositoryIds ?? [])];
  const index = repoIndex(base, repositories, removedRepositoryIds);
  const rows = patch.runs ?? [];
  const runs = rows.map(row => {
    const repo = index.get(row.repositoryId);
    if (!repo) throw new Error('Unknown World repository');
    return projectRun(row, repo, at);
  });
  return {
    baseRevision: patch.baseRevision, revision: patch.revision, at: patch.at,
    repositories, runs, removedRepositoryIds, removedRunIds: [...(patch.removedRunIds ?? [])],
    replaceHistory: rows.filter(row => row.history !== undefined).map(row => row.id),
    replaceTransitions: rows.filter(row => row.transitions !== undefined).map(row => row.id),
  };
}

function mergeDetails(current: RunDetails, previous: RunDetails, history: boolean, transitions: boolean) {
  const next = { ...current };
  if (!history) {
    next.executions = previous.executions;
    next.complete = previous.complete;
  }
  if (!transitions) {
    const observation = current.observations?.at(-1);
    if (!observation) throw new Error('Missing World observation');
    next.observations = appendObservations(previous.observations ?? [], observation);
  }
  return next;
}

export function runChanges(patch: WorldDelta) {
  const incoming = unique(patch.runs, r => r.run);
  const removed = new Set(patch.removedRunIds);
  const history = new Set(patch.replaceHistory);
  const transitions = new Set(patch.replaceTransitions);
  for (const id of removed) {
    if (incoming.has(id)) throw new Error('Conflicting World run edits');
  }
  function update(prev: Expedition, next: Expedition) {
    if (prev.repoId !== next.repoId || prev.startedMs !== next.startedMs) throw new Error('Changed World run identity');
    return { ...next, runDetails: mergeDetails(next.runDetails!, prev.runDetails!, history.has(next.run), transitions.has(next.run)) };
  }
  return { incoming, removed, update };
}

// Unchanged observations reuse the old array. History, identity and visible labels must also match.
function sameScene(a: Expedition, b: Expedition) {
  const before = a.runDetails!, after = b.runDetails!;
  return a.title === b.title && a.endedMs === b.endedMs && before.result == null && after.result == null
    && before.graphId === after.graphId && before.factoryId === after.factoryId
    && before.executions === after.executions && before.observations === after.observations;
}

function mergeRuns(base: HostSnapshot, patch: WorldDelta, repos: Map<string, Factory>) {
  const { incoming, removed, update } = runChanges(patch);
  const next: Expedition[] = [];
  let controlsOnly = patch.repositories.length + patch.removedRepositoryIds.length + removed.size === 0;
  for (const run of base.expeditionTimeline) {
    const repo = repos.get(run.repoId!);
    const replacement = incoming.get(run.run);
    if (removed.has(run.run)) continue;
    if (replacement) {
      const merged = update(run, replacement);
      controlsOnly &&= sameScene(run, merged);
      next.push(merged);
    } else if (repo) next.push(run.repoName === repo.factory ? run : { ...run, repoName: repo.factory });
    incoming.delete(run.run);
  }
  for (const run of incoming.values()) {
    if (!repos.has(run.repoId!)) throw new Error('Unknown World repository');
    next.push(run);
  }
  return { timeline: next, controlsOnly: controlsOnly && !incoming.size };
}

/** Update the viewer atomically. Old objects are still used by the displayed frame. */
export function reducePatch(base: HostSnapshot, patch: WorldDelta) {
  checkRevision(patch.baseRevision);
  checkRevision(patch.revision);
  if (patch.baseRevision !== base.hostRevision || patch.revision <= patch.baseRevision) {
    throw new Error('World revision gap');
  }
  if (timestamp(patch.at) < timestamp(base.at)) throw new Error('World observation time moved backwards');
  const repos = repoIndex(new Map(base.factories.map(r => [r.repoId!, r])), patch.repositories, patch.removedRepositoryIds);
  const { timeline, controlsOnly } = mergeRuns(base, patch, repos);
  const snapshot = {
    ...base, at: patch.at, hostRevision: patch.revision,
    factories: patch.repositories.length || patch.removedRepositoryIds.length ? [...repos.values()] : base.factories,
    expeditions: timeline.filter(e => e.endedMs == null), expeditionTimeline: timeline,
  };
  return { snapshot, controlsOnly };
}

export function applyPatch(base: HostSnapshot, patch: WorldDelta) {
  return reducePatch(base, patch).snapshot;
}
