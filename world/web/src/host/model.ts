// The only inputs needed by a host. IDs are scoped by the host, never paths or list offsets.
import type {
  GraphEdge, HostedRunAction, RunDetailsNodesItem, RunExecution, SnapshotData,
} from '../generated/snapshot.js';

export interface WorldProfile {
  factoryId: string;
  name: string;
  graphId: string;
  nodes: readonly RunDetailsNodesItem[];
  edges: readonly GraphEdge[];
  canStart?: boolean;
}

export interface WorldRepository {
  id: string;
  name: string;
  profiles?: readonly WorldProfile[];
  canStart?: boolean;
}

export interface WorldWorker {
  node: string;
  /** Required when multiple executions occupy one node. Unique within the run. */
  executionId?: string;
  workerId?: string;
  model?: string;
}

type RunState =
  | { phase: 'queued' | 'admitted'; waitingReason?: string }
  | { phase: 'running' | 'stopping'; workers: readonly WorldWorker[] }
  | { phase: 'suspended'; reason: 'command' | 'request' | 'wait' }
  | { phase: 'finished'; endedAt: string; result: 'succeeded' | 'failed' | 'cancelled' | 'expired'; reason?: string; pullRequestUrl?: string };

/** The host may supply earlier transitions at startup or after a resync. */
export type WorldTransition = Exclude<RunState, { phase: 'finished' }> & {
  at: string;
  hasRequest?: boolean;
};

export type WorldRun = RunState & {
  id: string;
  title: string;
  repositoryId: string;
  factoryId?: string;
  graphId?: string;
  startedAt: string;
  hasRequest?: boolean;
  actions?: readonly HostedRunAction[];
  /** Only published execution evidence. Times inside executions are Unix milliseconds. */
  transitions?: readonly WorldTransition[];
  history?: { executions: readonly RunExecution[]; complete: boolean };
};

export interface WorldData {
  /** A monotonically increasing position within a single authorized view. */
  revision?: number;
  at: string;
  repositories: readonly WorldRepository[];
  runs: readonly WorldRun[];
}

/** An atomic change from baseRevision to revision. Omitted collections are unchanged. */
export interface WorldPatch {
  baseRevision: number;
  revision: number;
  at: string;
  repositories?: readonly WorldRepository[];
  runs?: readonly WorldRun[];
  removedRepositoryIds?: readonly string[];
  removedRunIds?: readonly string[];
}

export type WorldUpdate = WorldData | WorldPatch;

export type WorldSource = (publish: (data: WorldUpdate) => void) => () => void;
export type HostSnapshot = SnapshotData;
