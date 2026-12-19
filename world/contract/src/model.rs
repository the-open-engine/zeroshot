//! Portable native identities and relationships, shared with snapshot-v1.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

macro_rules! record {
    ($name:ident { required { $($req:ident: $rt:ty,)* }
        optional { $($(#[$attr:meta])* $opt:ident: $ot:ty,)* } nullable { $($null:ident: $nt:ty,)* } }) => {
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase")]
        pub struct $name {
            $(#[serde(default)] pub $req: $rt,)*
            $( $(#[$attr])* #[serde(default, skip_serializing_if = "Option::is_none")]
              #[schemars(transform = non_null)] pub $opt: Option<$ot>,)*
            $(#[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
              pub $null: Option<$nt>,)*
            #[serde(flatten)]
            pub extra: Map<String, Value>,
        }
    };
}
macro_rules! string_enum {
    ($name:ident { $first:ident => $first_value:literal, $($variant:ident => $value:literal,)* }) => {
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
        pub enum $name {
            #[default] #[serde(rename = $first_value)] $first,
            $(#[serde(rename = $value)] $variant,)*
        }
    };
}
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum FlowNode {
    Node {
        name: String,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Seq {
        items: Vec<FlowNode>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Par {
        branches: Vec<FlowNode>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Loop {
        body: Box<FlowNode>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schemars(transform = non_null)]
        name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schemars(transform = non_null)]
        max: Option<i64>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    Branch {
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schemars(transform = non_null)]
        main: Option<Box<FlowNode>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schemars(transform = non_null)]
        alts: Option<Vec<FlowNode>>,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
}
// Option::None is omitted by serde on these fields, so null is not an output value.
pub(crate) fn non_null(schema: &mut schemars::Schema) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    if let Some(Value::Array(types)) = object.get_mut("type") {
        types.retain(|t| t != "null");
        if types.len() == 1 {
            let only = types[0].clone();
            object.insert("type".into(), only);
        }
    }
    if let Some(Value::Array(variants)) = object.get_mut("anyOf") {
        variants.retain(|v| v["type"] != "null");
        if variants.len() == 1 {
            let variant = variants.remove(0);
            object.remove("anyOf");
            object.extend(variant.as_object().cloned().unwrap_or_default());
        }
    }
}

record! { RunDetailsNodesItem {
   required {
       name: String,
       kind: String,
       stage: i64,
   }
   optional {
       model: String,
   }
   nullable {

   }
}}

record! { GraphEdge {
    required {
        from: String,
        to: String,
    }
    optional {
        r#loop: bool,
    }
    nullable {}
}}
