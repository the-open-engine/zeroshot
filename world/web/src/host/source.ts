import type { WorldProfile, WorldRepository, WorldRun, WorldUpdate } from './model.js';

export interface RunEvidence {
  profile?: WorldProfile;
  history: NonNullable<WorldRun['history']>;
}

export interface RunAdapter<T> {
  id(row: T): string;
  /** Include all visible fields and permissions. Rows must remain immutable. */
  unchanged(previous: T, next: T): boolean;
  project(row: T): { repository: Pick<WorldRepository, 'id' | 'name'>; run: WorldRun };
  load?(row: T, signal: AbortSignal): Promise<RunEvidence>;
}

/** Why on-demand history did not arrive. Only `failed` is worth retrying for the same run. */
export type RunHistoryFailure = 'removed' | 'closed' | 'failed';

export class RunHistoryError extends Error {
  constructor(readonly reason: RunHistoryFailure, options?: ErrorOptions) {
    super(reason === 'removed' ? 'Run is no longer available' : reason === 'closed' ? 'World source closed' : 'History unavailable',
      options);
    this.name = 'RunHistoryError';
  }
}

type Entry<T> = ReturnType<RunAdapter<T>['project']> & { row: T; evidence?: RunEvidence };

function observed(run: WorldRun) {
  const start = Date.parse(run.startedAt);
  const end = run.phase === 'finished' ? Date.parse(run.endedAt) : start;
  return end >= start ? end : NaN;
}

function withEvidence<T>(entry: Entry<T>, replace: boolean) {
  const { run, evidence } = entry;
  if (!evidence) return run;
  const profile = evidence.profile;
  return {
    ...run, factoryId: profile?.factoryId ?? run.factoryId, graphId: profile?.graphId ?? run.graphId,
    history: replace ? evidence.history : undefined,
  };
}

function repositories<T>(rows: Iterable<Entry<T>>) {
  const repos = new Map<string, WorldRepository>();
  const profiles = new Map<string, Map<string, WorldProfile>>();
  for (const { repository, evidence } of rows) {
    repos.set(repository.id, repository);
    if (!evidence?.profile) continue;
    const group = profiles.get(repository.id) ?? new Map<string, WorldProfile>();
    group.set(evidence.profile.factoryId, evidence.profile);
    profiles.set(repository.id, group);
  }
  for (const [id, group] of profiles) repos.set(id, { ...repos.get(id)!, profiles: [...group.values()] });
  return repos;
}

function sameRepo(before: WorldRepository | undefined, after: WorldRepository) {
  return before?.name === after.name && before.profiles?.length === after.profiles?.length
    && !after.profiles?.some((p, i) => p !== before.profiles?.[i]);
}

/** Turn immutable host lists or native row changes into one revision stream per authorized mount. */
export function createRunSource<T>(adapter: RunAdapter<T>, send: (update: WorldUpdate) => void) {
  const rows = new Map<string, Entry<T>>();
  let repos = new Map<string, WorldRepository>();
  const pending: Pending = new Map();
  let revision = 0;
  let time = 0;
  let closed = false;

  function clock() {
    time = Math.max(time, Date.now());
    return new Date(time).toISOString();
  }

  function resync() {
    if (closed) return;
    send({ revision: ++revision, at: clock(), repositories: [...repos.values()],
      runs: Array.from(rows.values(), entry => withEvidence(entry, true)) });
  }

  function publish(changed: WorldRun[], removedRunIds: string[]) {
    if (revision && !changed.length && !removedRunIds.length) return;
    const prior = repos;
    repos = repositories(rows.values());
    if (!revision) return resync();
    const baseRevision = revision;
    send({ baseRevision, revision: ++revision, at: clock(), runs: changed, removedRunIds,
      repositories: [...repos.values()].filter(repo => !sameRepo(prior.get(repo.id), repo)),
      removedRepositoryIds: [...prior.keys()].filter(id => !repos.has(id)) });
  }

  function project(row: T, id: string, before?: Entry<T>): Entry<T> | undefined {
    if (before && adapter.unchanged(before.row, row)) return before;
    const { run, repository } = adapter.project(row);
    if (run.id !== id || run.repositoryId !== repository.id) throw new Error('Inconsistent World row identity');
    const at = observed(run);
    if (!Number.isFinite(at)) return;
    time = Math.max(time, at);
    return { row, run, repository, evidence: before?.evidence };
  }

  const collect = collector(adapter, rows, project);

  // Only removal ends a history read. Removal covers deletion, lost access and an unreadable row.
  function cancel(id: string) {
    pending.get(id)?.controller.abort('removed');
    pending.delete(id);
  }

  function update(input: readonly T[], remove?: readonly string[]) {
    if (closed) return [];
    const { replacements, skipped, removed } = collect(input, remove);
    for (const id of removed) {
      cancel(id);
      rows.delete(id);
    }
    // A status, worker or permission change keeps the read. Its evidence attaches to the newest row.
    for (const [id, entry] of replacements) rows.set(id, entry);
    publish(Array.from(replacements.values(), entry => withEvidence(entry, false)), removed);
    return skipped;
  }

  const loadRun = historyLoader(adapter, rows, pending, publish);

  function close() {
    closed = true;
    for (const job of pending.values()) job.controller.abort('closed');
    pending.clear();
    rows.clear();
    repos.clear();
  }

  return { publish: (input: readonly T[]) => update(input), change: (input: readonly T[], remove: readonly string[] = []) =>
    update(input, remove), resync, loadRun, close };
}

type Pending = Map<string, { controller: AbortController; promise: Promise<void> }>;

function historyLoader<T>(adapter: RunAdapter<T>, rows: Map<string, Entry<T>>, pending: Pending,
  publish: (runs: WorldRun[], removed: string[]) => void) {
  return async function loadRun(id: string) {
    const entry = rows.get(id);
    if (!entry) throw new RunHistoryError('removed');
    if (!adapter.load) throw new RunHistoryError('failed');
    if (entry.run.phase === 'finished' && entry.evidence?.history.complete) return;
    const job = pending.get(id);
    if (job) return job.promise;
    const controller = new AbortController();
    const current = () => pending.get(id)?.controller === controller;
    const ended = () => new RunHistoryError(controller.signal.reason === 'closed' ? 'closed' : 'removed');
    // Settle on abort even if the adapter ignores its signal.
    const aborted = new Promise<never>((_, reject) => controller.signal.addEventListener('abort', () => reject(ended())));
    const read = adapter.load(entry.row, controller.signal).then(evidence => {
      if (!current()) throw ended();
      const latest = rows.get(id)!;
      latest.evidence = evidence;
      publish([withEvidence(latest, true)], []);
    }, error => {
      throw controller.signal.aborted ? ended() : new RunHistoryError('failed', { cause: error });
    });
    read.catch(() => {});
    const promise = Promise.race([read, aborted]).finally(() => {
      if (current()) pending.delete(id);
    });
    pending.set(id, { controller, promise });
    return promise;
  };
}

function collector<T>(adapter: RunAdapter<T>, rows: Map<string, Entry<T>>,
  project: (row: T, id: string, before?: Entry<T>) => Entry<T> | undefined) {
  return function collect(input: readonly T[], remove?: readonly string[]) {
    const seen = new Set(remove);
    const replacements = new Map<string, Entry<T>>();
    const skipped: string[] = [];
    for (const row of input) {
      const id = adapter.id(row);
      if (seen.has(id)) throw new Error('Conflicting World run ID');
      seen.add(id);
      const before = rows.get(id);
      const entry = project(row, id, before);
      if (!entry) skipped.push(id);
      else if (entry !== before) replacements.set(id, entry);
    }
    const missing = remove ?? [...rows.keys()].filter(id => !seen.has(id));
    return { replacements, skipped, removed: [...missing, ...skipped].filter(id => rows.has(id)) };
  };
}
