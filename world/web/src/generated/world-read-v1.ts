// Generated from Rust by cargo run -p zeroshot-world-core --example snapshot_contract. Do not edit.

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

export type Changes = {
  baseRevision: number;
  capabilities: ReadCapabilities;
  changes: WorkspaceChanges;
  coverage: ReadCoverage;
  position: ViewPosition;
};

export type Checkpoint = {
  capabilities: ReadCapabilities;
  coverage: ReadCoverage;
  position: ViewPosition;
  state: (WorkspaceState);
};

export type Coverage = "complete" | "partial" | "unavailable" | "unsupported" | "redacted";

export type DetailResource = ({
  id: EntityId;
  kind: "repository";
} | {
  id: EntityId;
  kind: "execution_history";
});

export type Edits = {
  remove: Array<EntityId>;
  upsert: Array<RepositoryRecord>;
};

export type Edits2 = {
  remove: Array<EntityId>;
  upsert: Array<FactoryRecord>;
};

export type Edits3 = {
  remove: Array<EntityId>;
  upsert: Array<GraphVersion>;
};

export type Edits4 = {
  remove: Array<EntityId>;
  upsert: Array<RunRecord>;
};

export type Edits5 = {
  remove: Array<EntityId>;
  upsert: Array<ExecutionRecord>;
};

export type Edits6 = {
  remove: Array<EntityId>;
  upsert: Array<SessionRecord>;
};

export type Edits7 = {
  remove: Array<EntityId>;
  upsert: Array<ArtifactRecord>;
};

export type Edits8 = {
  remove: Array<EntityId>;
  upsert: Array<ManagedWork>;
};

export type EntityId = {
  id: string;
  source: string;
};

export type EntityKind = "repository" | "factory" | "graph" | "run" | "execution" | "session" | "artifact" | "work";

export type ExecutionHistory = {
  coverage: Coverage;
  executions: Array<ExecutionRecord>;
  next?: (ReadCursor | null);
  position: ViewPosition;
  run: EntityId;
};

export type ExecutionRecord = {
  id: (EntityId);
  node: string;
  parent?: EntityId;
  run: (EntityId);
  state?: string;
};

export type FactoryRecord = {
  id: (EntityId);
  label: string;
};

export type FactoryRepositoryLink = {
  factory: (EntityId);
  repository: (EntityId);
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

export type GraphEdge = {
  from: string;
  loop?: boolean;
  to: string;
};

export type GraphVersion = {
  edges: Array<GraphEdge>;
  factory?: EntityId;
  flow?: FlowNode;
  id: (EntityId);
  nodes: Array<RunDetailsNodesItem>;
  version: string;
};

export type ManagedWork = {
  factory?: EntityId;
  id: (EntityId);
  repository?: EntityId;
  runs?: Array<EntityId>;
  status?: string;
  title: string;
};

export type ReadCapabilities = {
  actions: boolean;
  executionHistory: boolean;
  repositoryDetail: boolean;
};

export type ReadCoverage = {
  git: Coverage;
  history: Coverage;
  sessions: Coverage;
};

export type ReadCursor = {
  position: ViewPosition;
  resource: DetailResource;
  token: string;
};

export type RepositoryDetail = {
  coverage: Coverage;
  files: Array<RepositoryFile>;
  next?: (ReadCursor | null);
  position: ViewPosition;
  repository: EntityId;
};

export type RepositoryFile = {
  lines: number;
  path: string;
};

export type RepositoryLink = {
  from: (EntityId);
  kind: string;
  to: (EntityId);
};

export type RepositoryRecord = {
  checkoutRoot?: (string | null);
  id: (EntityId);
  label: string;
  repoRoot?: string;
  webUrl?: string;
};

export type RunDetailsNodesItem = {
  kind: string;
  model?: string;
  name: string;
  stage: number;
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

export type VerifiedAlias = {
  alias: (EntityId);
  canonical: (EntityId);
  kind: (EntityKind);
};

export type ViewIdentity = {
  id: string;
  scope: WorkspaceScope;
};

export type ViewPosition = {
  revision: number;
  view: ViewIdentity;
};

export type WorkspaceChanges = {
  aliases?: Array<VerifiedAlias>;
  artifacts: Edits7;
  eligibility?: Array<FactoryRepositoryLink>;
  executions: Edits5;
  extensionObservations?: (Array<WorkspaceExtensions> | null);
  extensions?: Record<string, unknown>;
  factories: Edits2;
  graphs: Edits3;
  repositories: Edits;
  repositoryRelations?: Array<RepositoryLink>;
  runs: Edits4;
  sessions: Edits6;
  work: Edits8;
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

export type WorldRead = ({
  data: Checkpoint;
  kind: "world.checkpoint/v1";
} | {
  data: Changes;
  kind: "world.changes/v1";
} | {
  data: RepositoryDetail;
  kind: "world.repository/v1";
} | {
  data: ExecutionHistory;
  kind: "world.execution-history/v1";
});
