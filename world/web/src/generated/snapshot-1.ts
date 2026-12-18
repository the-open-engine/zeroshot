// Generated from Rust by cargo run -p zeroshot-world-core --example snapshot_contract. Do not edit.
import type { ExternalAgentReview } from './snapshot-2';
import type { ExternalAgentSubagentsItem } from './snapshot-2';
import type { Folder } from './snapshot-2';
import type { FolderStat } from './snapshot-2';
import type { HarnessStyle } from './snapshot-2';
import type { HealthSignal } from './snapshot-2';
import type { PullRequest } from './snapshot-3';
import type { RunDetails } from './snapshot-3';
import type { Settlement } from './snapshot-4';
import type { Severity } from './snapshot-4';
import type { Steering } from './snapshot-4';

export type Activity = {
  at: string;
  editPaths?: Array<string>;
  folder?: string;
  kind: string;
  step?: string;
  text: string;
};

export type AgentOutcome = {
  at: string;
  id: string;
  kind: (AgentOutcomeKind);
};

export type AgentOutcomeKind = "finished" | "failed";

export type ArtifactRecord = {
  execution?: EntityId;
  id: (EntityId);
  kind?: string;
  name?: string;
  path?: string;
  repository?: EntityId;
  run?: EntityId;
  session?: EntityId;
  url?: string;
};

export type BacklogItem = {
  labels?: Array<string>;
  number: number;
  priority?: (string | null);
  priorityRank?: number;
  title?: string;
  updatedAt?: string;
  url?: string;
};

export type BranchStatus = {
  ahead?: (number | null);
  branch?: string;
  checkoutRoot?: (string | null);
  dirty?: (boolean | null);
  prStatus?: string;
  pullRequests?: Array<PullRequest>;
  unpushed?: (boolean | null);
  upstreamKnown?: boolean;
  worktree?: boolean;
};

export type Category = {
  bad: number;
  delivered: number;
  name: string;
  total: number;
};

export type Change = {
  appliedAt?: string;
  appliedMs?: (number | null);
  at?: string;
  proposal: string;
  reason?: string;
  resolvedAt?: string;
  resolvedMs?: (number | null);
  status?: string;
};

export type Collision = {
  agents: Array<CollisionAgent>;
  checkoutRoot: string;
  id: string;
  paths: Array<string>;
  repoId?: string;
  repoRoot: string;
  scope?: string;
  settlement: string;
  severity: Severity;
};

export type CollisionAgent = {
  agentId: (string | null);
  checkoutRoot: string;
  harness: string;
  id: string;
  kind: string;
  label: string;
  run: (string | null);
  step: (string | null);
};

export type ConnectionEdge = {
  channel: (ConnectionEdgeChannel);
  score: number;
  source: string;
  support: number;
  target: string;
};

export type ConnectionEdgeChannel = "reference" | "co_change";

export type Connections = {
  at: number;
  edges: Array<ConnectionEdge>;
};

export type CrewMember = {
  active?: boolean;
  executionId?: string;
  folder?: (string | null);
  graphKind?: string;
  health?: Array<HealthSignal>;
  kind?: string;
  lastSeen?: (string | null);
  model?: string;
  parallel?: (string | null);
  recent?: Array<Activity>;
  stage?: number;
  started?: (string | null);
  step: string;
  workerId?: string;
};

export type Diff = {
  added?: number;
  branch?: string;
  deleted?: number;
  files?: number;
  folderStats?: Array<FolderStat>;
  folders?: Array<string>;
  topFiles?: Array<DiffTopFilesItem>;
};

export type DiffTopFilesItem = {
  added: number;
  deleted: number;
  path: string;
};

export type EntityId = {
  id: string;
  source: string;
};

export type EntityKind = "repository" | "factory" | "graph" | "run" | "execution" | "session" | "artifact" | "work";

export type ExecutionRecord = {
  id: (EntityId);
  node: string;
  parent?: EntityId;
  run: (EntityId);
  state?: string;
};

export type Expedition = {
  ahead?: (number | null);
  attachedTo?: string;
  branch?: string;
  canonicalRepoRoot?: string;
  checkoutRoot?: (string | null);
  crew?: Array<CrewMember>;
  cwd?: string;
  dirty?: (boolean | null);
  ended?: string;
  endedAt?: string;
  endedMs?: (number | null);
  executions?: (Array<ExpeditionExecutionsItem> | null);
  folder?: string;
  folders?: Array<Folder>;
  health?: Array<HealthSignal>;
  outcome?: string;
  prStatus?: string;
  prUrl?: string;
  pullRequests?: Array<PullRequest>;
  recent?: Array<Activity>;
  repoId?: string;
  repoName?: string;
  repoRoot?: string;
  revision?: string;
  run: string;
  runDetails?: (RunDetails | null);
  settlement?: Settlement;
  started?: string;
  startedMs?: (number | null);
  state?: string;
  steering?: Steering;
  step?: string;
  stepStarted?: string;
  steps?: Array<[string, (number | null), (number | null)]>;
  title: string;
  unpushed?: (boolean | null);
  upstreamKnown?: boolean;
  webUrl?: string;
  worktree?: boolean;
};

export type ExpeditionExecutionsItem = {
  execution: string;
  started?: (string | null);
  step?: string;
};

export type ExternalAgent = {
  action?: string;
  ahead?: (number | null);
  attachedTo?: string;
  branch?: string;
  checkoutRoot?: (string | null);
  cwd?: string;
  dirty?: (boolean | null);
  editTrail?: Array<[number, number, number, string]>;
  ended?: string;
  endedAt?: string;
  endedMs?: (number | null);
  file?: string;
  fileTrail?: Array<[number, string]>;
  folder?: string;
  harness?: string;
  harnessStyle?: HarnessStyle;
  harnessStyleTrail?: Array<[number, HarnessStyle]>;
  health?: Array<HealthSignal>;
  id: string;
  label?: string;
  lastActive?: string;
  linesAdded?: number;
  linesRemoved?: number;
  live?: boolean;
  managed?: boolean;
  model?: string;
  models?: Array<ExternalAgentModelsItem>;
  observations?: Array<ExternalAgentObservationsItem>;
  outcomes?: Array<AgentOutcome>;
  parentId?: string;
  pid?: number;
  posture?: string;
  prStatus?: string;
  prUrl?: string;
  pullRequests?: Array<PullRequest>;
  queuedCount?: number;
  recent?: Array<Activity>;
  repoId?: string;
  repoRoot?: string;
  review?: ExternalAgentReview;
  routedFrom?: string;
  sessionId?: string;
  spans?: Array<Array<number>>;
  started?: string;
  startedAt?: string;
  startedMs?: (number | null);
  state?: string;
  status?: string;
  steering?: Steering;
  subagents?: Array<ExternalAgentSubagentsItem>;
  title: string;
  unpushed?: (boolean | null);
  unread?: boolean;
  upstreamKnown?: boolean;
  webUrl?: string;
  workPath?: string;
  workTrail?: Array<[number, string]>;
  worktree?: boolean;
};

export type ExternalAgentModelsItem = {
  description?: string;
  modelId: string;
  name?: string;
};

export type ExternalAgentObservationsItem = {
  action?: string;
  atMs: number;
  attachedTo?: string;
  branch?: string;
  checkoutRoot?: (string | null);
  cwd?: string;
  file?: string;
  folder?: string;
  harnessStyle?: HarnessStyle;
  health?: Array<HealthSignal>;
  lastActive?: string;
  managed?: boolean;
  recent?: Array<Activity>;
  repoId?: string;
  repoRoot?: string;
  state?: string;
  steering?: Steering;
  worktree?: boolean;
};
