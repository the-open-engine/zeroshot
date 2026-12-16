// Generated from Rust by cargo run -p zeroshot-world-core --example snapshot_contract. Do not edit.
import type { BacklogItem } from './snapshot-1';
import type { Folder } from './snapshot-2';
import type { Frame } from './snapshot-2';
import type { HostedRunAction } from './snapshot-2';
import type { Workflow } from './snapshot-4';

export type MergeQueueEntry = {
  branch?: string;
  head?: string;
  position: number;
  prNumber: number;
  ribbonColor?: (string | null);
  state: string;
  title?: string;
  url?: string;
};

export type Operations = {
  error?: string;
  workflows: Array<Workflow>;
};

export type PullRequest = {
  branch: string;
  ci: (PullRequestCi);
  head?: string;
  number: number;
  revision?: string;
  title?: string;
  url: string;
};

export type PullRequestCheck = {
  name?: string;
  state?: string;
  url?: string;
};

export type PullRequestCi = "running" | "passing" | "failing" | "unknown";

export type RecentFailure = {
  ageHours: number;
  atMs: number;
  id: string;
  kind: (RecentFailureKind);
  runId?: string;
  title: string;
};

export type RecentFailureKind = "run" | "rollback" | "ci";

export type Relation = {
  forward?: RelationForward;
  from: string;
  fromRepoId?: string;
  grade?: number;
  kind?: string;
  mutual?: boolean;
  reverse?: RelationReverse;
  submodule?: boolean;
  submodulePaths?: Array<string>;
  to: string;
  toRepoId?: string;
  toSlug?: string;
  weight?: number;
};

export type RelationForward = {
  count: number;
  files: Array<string>;
};

export type RelationReverse = {
  count: number;
  files: Array<string>;
};

export type ReleaseReplay = {
  commits: Array<ReleaseReplayCommitsItem>;
  folders: Array<Folder>;
  latestCommit: string;
  latestTag: string;
  previousCommit: string;
  previousTag: string;
  settlement: (Settlement);
};

export type ReleaseReplayCommitsItem = {
  at: string;
  sha: string;
};

export type RepoPipelineData = {
  backlog?: RepoPipelineDataBacklog;
  defaultBranch?: string;
  mainCi?: RepoPipelineDataMainCi;
  mergeQueue?: Array<MergeQueueEntry>;
  pullRequests?: Array<RichPullRequest>;
  recentFailures?: Array<RecentFailure>;
  release?: (RepoRelease | null);
  state?: string;
};

export type RepoPipelineDataBacklog = {
  items?: Array<BacklogItem>;
  total?: number;
};

export type RepoPipelineDataMainCi = "running" | "passing" | "failing" | "unknown";

export type RepoRelease = {
  name?: string;
  publishedAt?: string;
  tag: string;
  url?: string;
};

export type RichPullRequest = {
  branch: string;
  checks?: Array<PullRequestCheck>;
  ci: (RichPullRequestCi);
  head?: string;
  isDraft?: boolean;
  mergeState?: (string | null);
  number: number;
  reviewDecision?: (string | null);
  revision?: string;
  title?: string;
  updatedAt?: (string | null);
  url: string;
};

export type RichPullRequestCi = "running" | "passing" | "failing" | "unknown";

export type Run = {
  action?: RunAction;
  category?: string;
  ended?: (string | null);
  endedMs?: (number | null);
  finished?: (string | null);
  folders?: Array<string>;
  id: string;
  jobTitle?: string;
  lane?: string;
  outcome?: string;
  started?: (string | null);
  startedMs?: (number | null);
  state?: string;
  stepSpans?: Array<[string, (number | null), (number | null)]>;
  steps?: RunSteps;
  title?: string;
  trail?: Array<RunTrailItem>;
};

export type RunAction = {
  at: string;
  step: string;
  text: string;
};

export type RunArtifact = {
  kind?: string;
  name?: string;
  path?: string;
  url?: string;
};

export type RunDetails = {
  active?: Array<RunDetailsActiveItem>;
  allowedActions?: Array<HostedRunAction>;
  complete: boolean;
  delivery?: RunDetailsDelivery;
  endedAt?: number;
  executions: Array<RunExecution>;
  factoryId?: string;
  graphId?: string;
  graphTruncated?: boolean;
  hasRequest?: boolean;
  issueNumber?: string;
  nodes: Array<RunDetailsNodesItem>;
  observations?: Array<RunObservation>;
  phase?: string;
  result?: RunDetailsResult;
  source?: RunSource;
  suspensionReason?: string;
  topologyId?: string;
  truncated?: boolean;
  unavailable?: boolean;
  waitingReason?: string;
};

export type RunDetailsActiveItem = {
  executionId?: string;
  model?: string;
  node: string;
  workerId?: string;
};

export type RunDetailsDelivery = {
  links?: RunDetailsDeliveryLinks;
  mode?: string;
  pullRequestUrl?: string;
  url?: string;
};

export type RunDetailsDeliveryLinks = {
  url?: string;
};

export type RunDetailsNodesItem = {
  kind: string;
  model?: string;
  name: string;
  stage: number;
};

export type RunDetailsResult = {
  reason?: string;
  status?: string;
};

export type RunDiscovery = {
  reason?: RunDiscoveryReason;
  since?: string;
  state: (RunDiscoveryState);
};

export type RunDiscoveryReason = "startup" | "spawn_failed" | "timeout" | "bad_output" | "exit_failed" | "definition_missing" | "overdue";

export type RunDiscoveryState = "checking" | "ready" | "unavailable" | "incompatible" | "stale";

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

export type RunSource = "hosted";

export type RunSteps = (Array<string> | Array<[string, (number | null), (number | null)]>);

export type RunTrailItem = {
  at: (RunTrailItemAt);
  step: string;
};

export type RunTrailItemAt = (string | number);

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
