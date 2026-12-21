// Generated from Rust by cargo run -p zeroshot-world-core --example snapshot_contract. Do not edit.
import type { ArtifactRecord } from './snapshot-1';
import type { Collision } from './snapshot-1';
import type { EntityId } from './snapshot-1';
import type { EntityKind } from './snapshot-1';
import type { ExecutionRecord } from './snapshot-1';
import type { Expedition } from './snapshot-1';
import type { ExternalAgent } from './snapshot-1';
import type { Factory } from './snapshot-2';
import type { FactoryRecord } from './snapshot-2';
import type { FactoryRepositoryLink } from './snapshot-2';
import type { Folder } from './snapshot-2';
import type { Frame } from './snapshot-2';
import type { GraphVersion } from './snapshot-2';
import type { HarnessDescriptor } from './snapshot-2';
import type { HostConfig } from './snapshot-2';
import type { Job } from './snapshot-2';
import type { LoadingSnapshot } from './snapshot-3';
import type { ManagedWork } from './snapshot-3';
import type { Marker } from './snapshot-3';
import type { Relation } from './snapshot-3';
import type { ReleaseReplay } from './snapshot-3';
import type { RepositoryLink } from './snapshot-3';
import type { RepositoryRecord } from './snapshot-3';
import type { RunArtifact } from './snapshot-3';
import type { RunDetailsActiveItem } from './snapshot-3';
import type { RunDiscovery } from './snapshot-3';

export type RunExecution = {
  attempt: number;
  endedAt?: number;
  id: string;
  instance: string;
  mapIndices?: Array<number>;
  node: string;
  outcome?: RunExecutionOutcome;
  startedAt?: number;
  state: (RunExecutionState);
};

export type RunExecutionOutcome = {
  artifacts?: Array<RunArtifact>;
  artifactsTruncated?: boolean;
  feedback?: string;
  feedbackTruncated?: boolean;
  output?: string;
  outputTruncated?: boolean;
  signals?: Record<string, string>;
  status?: string;
};

export type RunExecutionState = "running" | "completed" | "voided";

export type RunObservation = {
  active?: Array<RunDetailsActiveItem>;
  at: number;
  hasRequest?: boolean;
  phase: string;
  suspensionReason?: string;
  waitingReason?: string;
};

export type RunRecord = {
  checkoutRoot?: (string | null);
  ended?: string;
  factory?: EntityId;
  graph?: EntityId;
  id: (EntityId);
  outcome?: string;
  parent?: EntityId;
  repository?: EntityId;
  revision?: string;
  started?: string;
  state?: string;
  title?: string;
};

export type RunSource = "hosted";

export type RunSteps = (Array<string> | Array<[string, (number | null), (number | null)]>);

export type RunTrailItem = {
  at: (RunTrailItemAt);
  step: string;
};

export type RunTrailItemAt = (string | number);

export type SessionObservation = {
  action?: string;
  atMs: number;
  file?: string;
  state?: string;
};

export type SessionRecord = {
  action?: string;
  ended?: string;
  execution?: EntityId;
  file?: string;
  id: (EntityId);
  lastActive?: string;
  live?: boolean;
  managed?: boolean;
  observations?: Array<SessionObservation>;
  parent?: EntityId;
  repository?: EntityId;
  run?: EntityId;
  spans?: Array<[number, number]>;
  started?: string;
  state?: string;
  title?: string;
};

export type Settlement = {
  commitDays?: Array<number>;
  firstAt?: string;
  head?: string;
  historicalFolders?: Array<Folder>;
  historyComplete?: boolean;
  lastAt?: string;
  locComplete?: boolean;
  ref?: string;
  releaseReplay?: (ReleaseReplay | null);
  stack?: string;
  stacks?: Array<string>;
  timeline?: Array<Frame>;
  totalCommits?: number;
  totalLoc?: number;
};

export type Severity = "file" | "folder";

export type SnapshotData = {
  at: string;
  cached?: boolean;
  collisions?: Array<Collision>;
  defaultFocus?: number;
  expeditionTimeline: Array<Expedition>;
  expeditions: Array<Expedition>;
  externalAgentTimeline: Array<ExternalAgent>;
  externalAgents: Array<ExternalAgent>;
  factories: Array<Factory>;
  harnesses?: Array<HarnessDescriptor>;
  hiddenTargets?: Array<string>;
  host?: HostConfig;
  hostRevision?: number;
  hydrating?: boolean;
  loading?: boolean;
  markerDiagnostics?: SnapshotDataMarkerDiagnostics;
  markers?: Array<Marker>;
  relations: Array<Relation>;
  runDiscovery?: RunDiscovery;
  schemaVersion: 1;
  workspaces?: Array<WorkspaceState>;
};

export type SnapshotDataMarkerDiagnostics = {
  skipped: number;
  unmatched: number;
};

export type Steering = {
  canSend?: boolean;
  canStop?: boolean;
  permissionMode?: string;
};

export type VerifiedAlias = {
  alias: (EntityId);
  canonical: (EntityId);
  kind: (EntityKind);
};

export type WorkItem = {
  at?: string;
  atMs?: (number | null);
  bad?: boolean;
  category?: string;
  closed?: number;
  closedAt?: string;
  closedMs?: (number | null);
  createdAt?: string;
  createdMs?: (number | null);
  delivered?: boolean;
  id?: string;
  kind?: string;
  link?: string;
  milestone?: string;
  number?: number;
  open?: number;
  priority?: string;
  priorityRank?: number;
  started?: string;
  startedMs?: (number | null);
  status?: string;
  summary?: string;
  title?: string;
};

export type Workflow = {
  active?: number;
  jobs: Array<Job>;
  name: string;
  state?: string;
};

export type WorkspaceExtensions = {
  scope: Record<string, unknown>;
  workspace: Record<string, unknown>;
};

export type WorkspaceScope = {
  id: string;
  sources: Array<string>;
};

export type WorkspaceState = {
  aliases: Array<VerifiedAlias>;
  artifacts: Array<ArtifactRecord>;
  eligibility: Array<FactoryRepositoryLink>;
  executions: Array<ExecutionRecord>;
  extensionObservations?: Array<WorkspaceExtensions>;
  factories: Array<FactoryRecord>;
  graphs: Array<GraphVersion>;
  repositories: Array<RepositoryRecord>;
  repositoryRelations: Array<RepositoryLink>;
  runs: Array<RunRecord>;
  scope: (WorkspaceScope);
  sessions: Array<SessionRecord>;
  work: Array<ManagedWork>;
};

export type WorldSnapshot = (SnapshotData | LoadingSnapshot);
