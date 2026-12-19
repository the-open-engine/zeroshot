//! Versioned authorized reads. Authentication and storage remain the host's responsibility.
pub mod example;
pub mod identity;
pub mod model;
mod projection;
mod reduce;
pub use projection::project_authorized;
pub use reduce::{ReadError, ViewCache};
use model::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Opaque host-issued identity; rotate on viewer, organization, grants or source-set changes.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ViewIdentity {
    pub id: String,
    pub scope: WorkspaceScope,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ViewPosition {
    pub view: ViewIdentity,
    /// Safe integer, monotonic only within this view; never a run-history cursor.
    #[schemars(range(max = 9_007_199_254_740_991_u64))]
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Coverage {
    Complete,
    Partial,
    Unavailable,
    Unsupported,
    Redacted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReadCoverage {
    pub git: Coverage,
    pub history: Coverage,
    pub sessions: Coverage,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReadCapabilities {
    pub repository_detail: bool,
    pub execution_history: bool,
    /// Informational only; actions use independently authorized host APIs.
    pub actions: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Checkpoint {
    pub position: ViewPosition,
    pub coverage: ReadCoverage,
    pub capabilities: ReadCapabilities,
    /// Complete authorized inventory, including empty collections. No implicit retention.
    #[serde(deserialize_with = "complete_state")]
    pub state: WorkspaceState,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Edits<T> {
    pub upsert: Vec<T>,
    pub remove: Vec<EntityId>,
}

/// Upserts replace whole rows, including omitted optional fields. Removals are explicit.
/// Relation arrays and extension maps, when supplied, replace the whole collection.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceChanges {
    pub repositories: Edits<RepositoryRecord>,
    pub factories: Edits<FactoryRecord>,
    pub graphs: Edits<GraphVersion>,
    pub runs: Edits<RunRecord>,
    pub executions: Edits<ExecutionRecord>,
    pub sessions: Edits<SessionRecord>,
    pub artifacts: Edits<ArtifactRecord>,
    pub work: Edits<ManagedWork>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(transform = model::non_null)]
    pub eligibility: Option<Vec<FactoryRepositoryLink>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(transform = model::non_null)]
    pub repository_relations: Option<Vec<RepositoryLink>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(transform = model::non_null)]
    pub aliases: Option<Vec<VerifiedAlias>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(default, deserialize_with = "present")]
    pub extension_observations: Option<Option<Vec<WorkspaceExtensions>>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(transform = model::non_null)]
    pub extensions: Option<Map<String, Value>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Changes {
    pub position: ViewPosition,
    #[schemars(range(max = 9_007_199_254_740_991_u64))]
    pub base_revision: u64,
    pub coverage: ReadCoverage,
    pub capabilities: ReadCapabilities,
    pub changes: WorkspaceChanges,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum DetailResource {
    Repository(EntityId),
    ExecutionHistory(EntityId),
}

/// The server must additionally bind and authenticate `token` to these fields. Not authority.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ReadCursor {
    pub position: ViewPosition,
    pub resource: DetailResource,
    pub token: String,
}

impl ReadCursor {
    pub fn validate(
        &self,
        position: &ViewPosition,
        resource: &DetailResource,
    ) -> Result<(), ReadError> {
        let same_resource = match (&self.resource, resource) {
            (DetailResource::Repository(a), DetailResource::Repository(b))
            | (DetailResource::ExecutionHistory(a), DetailResource::ExecutionHistory(b)) => {
                identity::same(a, b)
            }
            _ => false,
        };
        if self.position != *position || !same_resource || self.token.is_empty() {
            return Err(ReadError::CheckpointRequired);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RepositoryFile {
    /// Repository-relative, authorized display path. Never a machine path.
    pub path: String,
    pub lines: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RepositoryDetail {
    pub position: ViewPosition,
    pub repository: EntityId,
    pub coverage: Coverage,
    pub files: Vec<RepositoryFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<ReadCursor>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExecutionHistory {
    pub position: ViewPosition,
    pub run: EntityId,
    pub coverage: Coverage,
    pub executions: Vec<ExecutionRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<ReadCursor>,
}

/// Every route returns exactly one explicitly versioned read envelope.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum WorldRead {
    #[serde(rename = "world.checkpoint/v1")]
    Checkpoint(Checkpoint),
    #[serde(rename = "world.changes/v1")]
    Changes(Changes),
    #[serde(rename = "world.repository/v1")]
    Repository(RepositoryDetail),
    #[serde(rename = "world.execution-history/v1")]
    ExecutionHistory(ExecutionHistory),
}

impl RepositoryDetail {
    /// Validate before displaying or appending a page to a selected repository.
    pub fn validate(
        &self,
        position: &ViewPosition,
        repository: &EntityId,
    ) -> Result<(), ReadError> {
        if self.position != *position || !identity::same(&self.repository, repository) {
            return Err(ReadError::CheckpointRequired);
        }
        if self.files.iter().any(|file| {
            file.path.is_empty()
                || file.path.starts_with('/')
                || file.path.contains(['\\', ':', '\0'])
                || file.path.split('/').any(|part| part == ".." || part == ".")
        }) {
            return Err(ReadError::Invalid);
        }
        if let Some(next) = &self.next {
            next.validate(position, &DetailResource::Repository(repository.clone()))?;
        }
        Ok(())
    }
}

impl ExecutionHistory {
    /// Validate page identity independently of the history provider's own opaque token.
    pub fn validate(&self, position: &ViewPosition, run: &EntityId) -> Result<(), ReadError> {
        if self.position != *position || !identity::same(&self.run, run) {
            return Err(ReadError::CheckpointRequired);
        }
        if self
            .executions
            .iter()
            .any(|execution| !identity::same(&execution.run, run))
        {
            return Err(ReadError::Invalid);
        }
        if let Some(next) = &self.next {
            next.validate(position, &DetailResource::ExecutionHistory(run.clone()))?;
        }
        Ok(())
    }
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

// Snapshot-v1 retains its tolerant reader; a complete read checkpoint cannot omit inventory.
fn complete_state<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<WorkspaceState, D::Error> {
    let value = Value::deserialize(decoder)?;
    for field in [
        "scope",
        "repositories",
        "factories",
        "eligibility",
        "graphs",
        "runs",
        "executions",
        "sessions",
        "artifacts",
        "work",
        "repositoryRelations",
        "aliases",
    ] {
        if value.get(field).is_none() {
            return Err(serde::de::Error::custom("incomplete World checkpoint"));
        }
    }
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

impl PartialEq for ViewIdentity {
    fn eq(&self, other: &Self) -> bool {
        use std::collections::BTreeSet;
        self.id == other.id
            && self.scope.id == other.scope.id
            && self.scope.sources.iter().collect::<BTreeSet<_>>()
                == other.scope.sources.iter().collect::<BTreeSet<_>>()
    }
}
