// Generated from Rust by cargo run -p zeroshot-world-core --example snapshot_contract. Do not edit.
import type { Collision } from './snapshot-1';
import type { Expedition } from './snapshot-1';
import type { ExternalAgent } from './snapshot-1';
import type { Factory } from './snapshot-2';
import type { HarnessDescriptor } from './snapshot-2';
import type { HostConfig } from './snapshot-2';
import type { Job } from './snapshot-2';
import type { LoadingSnapshot } from './snapshot-2';
import type { Marker } from './snapshot-2';
import type { Relation } from './snapshot-3';
import type { RunDiscovery } from './snapshot-3';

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
  schemaVersion?: number;
};

export type SnapshotDataMarkerDiagnostics = {
  skipped: number;
  unmatched: number;
};

export type Steering = {
  canDeleteWorktree?: boolean;
  canInterrupt?: boolean;
  canSend?: boolean;
  canStop?: boolean;
  fallbackReason?: (string | null);
  mode?: string;
  modes?: Array<string>;
  pane?: string;
  permissionMode?: string;
  queuedCount?: number;
  reason?: string;
  resumeCmd?: string;
  transport?: (SteeringTransport | null);
  turnActive?: boolean;
};

export type SteeringTransport = "acp" | "cli";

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

export type WorldSnapshot = (SnapshotData | LoadingSnapshot);
