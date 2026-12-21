import type { Expedition, Factory } from '../generated/snapshot.js';
import type { HostSnapshot } from './model.js';
import { repoIndex, runChanges, type WorldDelta } from './patch.js';
import { timestamp } from './project.js';

/** The host needs grants and recovery records. Only reconnects and snapshot consumers need arrays. */
export class Checkpoint {
  private runs: Map<string, Expedition>;
  repositories: Map<string, Factory>;
  revision?: number;
  at: string;
  private readonly host: HostSnapshot['host'];

  constructor(snapshot: HostSnapshot) {
    this.runs = new Map(snapshot.expeditionTimeline.map(row => [row.run, row]));
    this.repositories = new Map(snapshot.factories.map(repo => [repo.repoId!, repo]));
    this.host = snapshot.host;
    this.revision = snapshot.hostRevision;
    this.at = snapshot.at;
  }

  run(id: string) { return this.runs.get(id); }

  snapshot(): HostSnapshot {
    const expeditionTimeline = [...this.runs.values()];
    return {
      schemaVersion: 1, host: this.host, hostRevision: this.revision, at: this.at,
      factories: [...this.repositories.values()], expeditionTimeline,
      expeditions: expeditionTimeline.filter(row => row.endedMs == null),
      externalAgents: [], externalAgentTimeline: [], relations: [],
    };
  }

  apply(delta: WorldDelta) {
    if (timestamp(delta.at) < timestamp(this.at)) throw new Error('World observation time moved backwards');
    const repos = repoIndex(this.repositories, delta.repositories, delta.removedRepositoryIds);
    const { incoming, removed, update } = runChanges(delta);
    // Validate the entire transaction before any grant, deletion or revision becomes visible.
    for (const [id, row] of incoming) {
      const before = this.runs.get(id);
      if (before) incoming.set(id, update(before, row));
    }
    if (repos !== this.repositories) this.reconcile(repos, incoming, removed);
    for (const id of removed) this.runs.delete(id);
    for (const [id, row] of incoming) this.runs.set(id, row);
    this.repositories = repos;
    this.revision = delta.revision;
    this.at = delta.at;
  }

  private reconcile(repos: Map<string, Factory>, incoming: Map<string, Expedition>, removed: Set<string>) {
    for (const [id, row] of this.runs) {
      if (incoming.has(id) || removed.has(id)) continue;
      const repo = repos.get(row.repoId!);
      if (!repo) removed.add(id);
      else if (repo.factory !== row.repoName) incoming.set(id, { ...row, repoName: repo.factory });
    }
  }
}
