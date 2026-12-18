//! Native identities and relationships. No field here describes map placement.
use super::*;

record! { EntityId {
    required { source: String, id: String, }
    optional {} nullable {}
}}

record! { WorkspaceScope {
    required { id: String, sources: Vec<String>, }
    optional {} nullable {}
}}

record! { WorkspaceState {
    required {
        scope: WorkspaceScope,
        repositories: Vec<RepositoryRecord>,
        factories: Vec<FactoryRecord>,
        eligibility: Vec<FactoryRepositoryLink>,
        graphs: Vec<GraphVersion>,
        runs: Vec<RunRecord>,
        executions: Vec<ExecutionRecord>,
        sessions: Vec<SessionRecord>,
        artifacts: Vec<ArtifactRecord>,
        work: Vec<ManagedWork>,
        repository_relations: Vec<RepositoryLink>,
        aliases: Vec<VerifiedAlias>,
    }
    optional { extension_observations: Vec<WorkspaceExtensions>, } nullable {}
}}

record! { RepositoryRecord {
    required { id: EntityId, label: String, }
    optional { repo_root: String, web_url: String, }
    nullable { checkout_root: Option<String>, }
}}

// Original additive fields from overlapping observations. Conflicting values
// stay here rather than selecting an identity namespace or a metadata winner.
record! { WorkspaceExtensions {
    required { workspace: Map<String, Value>, scope: Map<String, Value>, }
    optional {} nullable {}
}}

record! { FactoryRecord {
    required { id: EntityId, label: String, }
    optional {} nullable {}
}}

record! { FactoryRepositoryLink {
    required { factory: EntityId, repository: EntityId, }
    optional {} nullable {}
}}

// Each ID identifies one immutable admitted version, never a mutable profile name.
record! { GraphVersion {
    required {
        id: EntityId, version: String,
        nodes: Vec<RunDetailsNodesItem>, edges: Vec<GraphEdge>,
    }
    optional { factory: EntityId, flow: FlowNode, }
    nullable {}
}}

record! { RunRecord {
    required { id: EntityId, }
    optional {
        title: String, state: String, outcome: String,
        factory: EntityId, repository: EntityId, graph: EntityId, parent: EntityId,
        revision: String, started: String, ended: String,
    }
    nullable { checkout_root: Option<String>, }
}}

record! { ExecutionRecord {
    required { id: EntityId, run: EntityId, node: String, }
    optional { parent: EntityId, state: String, }
    nullable {}
}}

record! { SessionRecord {
    required { id: EntityId, }
    optional {
        title: String, run: EntityId, execution: EntityId, parent: EntityId,
        repository: EntityId, managed: bool,
        started: String, ended: String, state: String, live: bool,
        file: String, action: String, last_active: String,
        spans: Vec<(i64, i64)>, observations: Vec<SessionObservation>,
    }
    nullable {}
}}

// Observed session activity carries no renderer routing keys. Repository and
// execution ownership come only from the session's explicit identity links.
record! { SessionObservation {
    required { at_ms: i64, }
    optional { state: String, file: String, action: String, }
    nullable {}
}}

record! { ArtifactRecord {
    required { id: EntityId, }
    optional {
        name: String, kind: String, path: String, url: String,
        run: EntityId, execution: EntityId, session: EntityId, repository: EntityId,
    }
    nullable {}
}}

record! { ManagedWork {
    required { id: EntityId, title: String, }
    optional { factory: EntityId, repository: EntityId, runs: Vec<EntityId>, status: String, }
    nullable {}
}}

// References between repositories are evidence, never execution parentage.
record! { RepositoryLink {
    required { from: EntityId, to: EntityId, kind: String, }
    optional {} nullable {}
}}

// Same-key claims preserve admitted canonical identities. They terminate alias
// traversal; a competing mapping leaves the identity unresolved.
record! { VerifiedAlias {
    required { kind: EntityKind, alias: EntityId, canonical: EntityId, }
    optional {} nullable {}
}}

string_enum! { EntityKind {
    Repository => "repository",
    Factory => "factory",
    Graph => "graph",
    Run => "run",
    Execution => "execution",
    Session => "session",
    Artifact => "artifact",
    Work => "work",
}}
