// Generated from Rust by cargo run -p zeroshot-world-core --example snapshot_contract. Do not edit.
import type { Activity } from './snapshot-1';
import type { BranchStatus } from './snapshot-1';
import type { Category } from './snapshot-1';
import type { Change } from './snapshot-1';
import type { Collision } from './snapshot-1';
import type { Connections } from './snapshot-1';
import type { CrewMember } from './snapshot-1';
import type { Diff } from './snapshot-1';
import type { Expedition } from './snapshot-1';
import type { ExternalAgent } from './snapshot-1';
import type { Operations } from './snapshot-3';
import type { PullRequest } from './snapshot-3';
import type { Relation } from './snapshot-3';
import type { RepoPipelineData } from './snapshot-3';
import type { Run } from './snapshot-3';
import type { RunDetailsNodesItem } from './snapshot-3';
import type { RunDiscovery } from './snapshot-3';
import type { Settlement } from './snapshot-3';
import type { SnapshotDataMarkerDiagnostics } from './snapshot-4';
import type { WorkItem } from './snapshot-4';

export type Factory = {
  active?: boolean;
  ahead?: (number | null);
  alertTimeline?: Array<WorkItem>;
  auto?: boolean;
  baseBranch?: string;
  branch?: string;
  branches?: Array<BranchStatus>;
  canChat?: boolean;
  canStart?: boolean;
  categories?: Array<Category>;
  changeTimeline?: Array<Change>;
  changeUnderEvaluation?: (string | null);
  changes?: Array<Change>;
  checkoutRoot?: (string | null);
  connections?: Connections;
  deliveredLast24h?: number;
  deliveredTotal?: number;
  diff?: (Diff | null);
  dirty?: (boolean | null);
  epicTimeline?: Array<WorkItem>;
  epics?: Array<WorkItem>;
  error?: string;
  factory: string;
  folders?: Array<Folder>;
  githubUrl?: string;
  graph?: FlowNode;
  graphProfiles?: Array<GraphProfile>;
  history?: Array<WorkItem>;
  historyTotal?: number;
  jobsLast24h?: number;
  keptChanges?: number;
  kind?: string;
  lanes?: Array<Lane>;
  lastAgentActivityAt?: string;
  lastDelivery?: (string | null);
  lastRunFailed?: boolean;
  ledgerTimeline?: Array<WorkItem>;
  operations?: (Operations | null);
  ownerAlerts?: Array<WorkItem>;
  paused?: boolean;
  pipeline?: (RepoPipelineData | null);
  prStatus?: string;
  pullRequests?: Array<PullRequest>;
  queueTimeline?: Array<WorkItem>;
  repoId?: string;
  repoRoot?: string;
  restartRequested?: boolean;
  roster?: Array<CrewMember>;
  runTimeline?: Array<Run>;
  settlement?: Settlement;
  stallConfig?: FactoryStallConfig;
  stalled?: (string | null);
  targets?: Array<string>;
  triggers?: FactoryTriggers;
  unpushed?: (boolean | null);
  upstreamKnown?: boolean;
  waiting?: (Array<WorkItem> | null);
  workSource?: string;
  worktree?: boolean;
};

export type FactoryStallConfig = {
  hours: number;
  minJobs: number;
};

export type FactoryTriggers = {
  lastTriggeredAt?: string;
};

export type FlowNode = ({
  kind: "node";
  name: string;
} | {
  items: Array<FlowNode>;
  kind: "seq";
} | {
  branches: Array<FlowNode>;
  kind: "par";
} | {
  body: FlowNode;
  kind: "loop";
  max?: number;
  name?: string;
} | {
  alts?: Array<FlowNode>;
  kind: "branch";
  main?: FlowNode;
});

export type Folder = {
  childHistory?: Array<FolderChildSample>;
  children?: Array<FolderChildrenItem>;
  commits?: number;
  commits7d?: number;
  files?: number;
  loc?: number;
  name: string;
  recentCommits?: Array<FolderRecentCommitsItem>;
  stack?: string;
};

export type FolderChildSample = {
  children: Array<FolderChildrenItem>;
  total: number;
};

export type FolderChildrenItem = {
  files: number;
  loc: number;
  name: string;
  path: string;
  stack?: string;
};

export type FolderRecentCommitsItem = {
  at: string;
  author: string;
  sha: string;
  subject: string;
};

export type FolderStat = {
  added: number;
  deleted: number;
  files: number;
  name: string;
};

export type Frame = {
  at: string;
  folderLoc?: Record<string, number>;
  folders?: Record<string, number>;
  total: number;
  totalLoc?: number;
};

export type GraphEdge = {
  from: string;
  loop?: boolean;
  to: string;
};

export type GraphProfile = {
  canStart?: boolean;
  edges: Array<GraphEdge>;
  factoryId?: string;
  graphId: string;
  name: string;
  nodes: Array<RunDetailsNodesItem>;
  topologyId?: string;
};

export type HarnessDescriptor = {
  id: string;
  label: string;
  models?: Array<string>;
  name: string;
  style: (HarnessDescriptorStyle);
};

export type HarnessDescriptorStyle = {
  cloak: string;
  color: string;
  glow: string;
};

export type HarnessIdentity = {
  harness?: string;
  harnessStyle?: HarnessStyle;
  harnessStyleTrail?: Array<[number, HarnessStyle]>;
  label?: string;
};

export type HarnessStyle = {
  cloak: string;
  color: string;
  glow: string;
  name: string;
};

export type HealthKind = "rate-limited" | "retry-looping" | "context-pressure" | "quiet-stall";

export type HealthSignal = {
  detail: string;
  kind: HealthKind;
  label: string;
  severity: string;
};

export type HostConfig = {
  chat?: boolean;
  localActions?: boolean;
  toolbarLink?: HostLink;
  village?: boolean;
};

export type HostLink = {
  href: string;
  label: string;
};

export type HostedRunAction = "steer" | "answer" | "stop" | "resume";

export type Job = {
  finished?: (string | null);
  finishedMs?: (number | null);
  id: string;
  runs?: Array<Run>;
  scheduled?: string;
  scheduledMs?: (number | null);
  started?: string;
  startedMs?: (number | null);
  state?: string;
};

export type Lane = {
  ahead?: (number | null);
  branch?: string;
  checkout?: string;
  checkoutRoot?: (string | null);
  checkpoints?: (LaneCheckpoints | null);
  crew?: Array<CrewMember>;
  diff?: (Diff | null);
  dirty?: (boolean | null);
  ended?: (string | null);
  health?: Array<HealthSignal>;
  job?: (LaneJob | null);
  lane: string;
  prStatus?: string;
  prUrl?: string;
  pullRequests?: Array<PullRequest>;
  recent?: Array<Activity>;
  repoRoot?: string;
  run?: (string | null);
  started?: (string | null);
  state: (string | null);
  step?: (string | null);
  title?: (string | null);
  unpushed?: (boolean | null);
  upstreamKnown?: boolean;
  worktree?: boolean;
};

export type LaneCheckpoints = {
  loopIteration?: number;
  loopIterations?: Array<number>;
  visited?: Array<string>;
};

export type LaneJob = {
  category?: string;
  kind?: string;
  title?: string;
};

export type LoadingSnapshot = {
  at?: string;
  cached?: boolean;
  collisions?: Array<Collision>;
  defaultFocus?: number;
  expeditionTimeline?: Array<Expedition>;
  expeditions?: Array<Expedition>;
  externalAgentTimeline?: Array<ExternalAgent>;
  externalAgents?: Array<ExternalAgent>;
  factories?: Array<Factory>;
  harnesses?: Array<HarnessDescriptor>;
  hiddenTargets?: Array<string>;
  host?: HostConfig;
  hostRevision?: number;
  hydrating?: boolean;
  loading: true;
  markerDiagnostics?: SnapshotDataMarkerDiagnostics;
  markers?: Array<Marker>;
  relations?: Array<Relation>;
  runDiscovery?: RunDiscovery;
  schemaVersion?: number;
};

export type Marker = {
  at: string;
  attachedTo?: string;
  id: string;
  kind: string;
  label?: (string | null);
  path?: string;
  repo: string;
  repoId?: string;
  severity?: MarkerSeverity;
  source?: string;
  until?: (string | null);
  url?: (string | null);
};

export type MarkerSeverity = "info" | "ok" | "warn" | "error";
