//! Full, read-only Active Memory export, independent of recall and publication.
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
#[path = "memory_export/unique_json.rs"]
mod unique_json;

pub const MEMORY_EXPORT_KIND: &str = "openengine.memory-export/v1";
pub const MEMORY_EXPORT_PATH: &str = "/native-v2/memory/export";
pub const MEMORY_EXPORT_FORMAT_VERSION: u32 = 1;
pub const MAX_MEMORY_EXPORT_REQUEST_BYTES: usize = 8 * 1024;
pub const MAX_MEMORY_EXPORT_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_MEMORY_EXPORT_LESSONS: usize = 10_000;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetMemoryExportDiscovery {
    pub kind: String,
}

// An invalid optional marker disables only this feature, never unrelated target operations.
pub(crate) fn deserialize_capability<'de, D: Deserializer<'de>>(
    decoder: D,
) -> Result<Option<TargetMemoryExportDiscovery>, D::Error> {
    let value = serde_json::Value::deserialize(decoder)?;
    Ok(serde_json::from_value(value).ok())
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryExportScope {
    Repository,
    Graph,
}

fn nullable<'de, D, T>(decoder: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(decoder)
}

// `required` alone removes Option's null branch in Schemars. Preserve both wire properties.
fn nullable_schema<T: JsonSchema>(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<T>>()
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryExportRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub repository_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "MemoryExportScope")]
    pub scope: Option<MemoryExportScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub graph_hash: Option<String>,
}

impl<'de> Deserialize<'de> for MemoryExportRequest {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        let value = unique_json::UniqueJson::deserialize(decoder)?;
        let serde_json::Value::Object(fields) = value.0 else {
            return Err(serde::de::Error::custom(
                "memory export request must be an object",
            ));
        };
        let mut request = Self::default();
        for (key, value) in fields {
            // Decode present fields directly, so explicit null is never an omitted filter.
            let value: String = serde_json::from_value(value)
                .map_err(|_| serde::de::Error::custom("memory export filters must be strings"))?;
            match key.as_str() {
                "repository" => request.repository = Some(value),
                "repository_id" => request.repository_id = Some(value),
                "scope" => {
                    request.scope = Some(match value.as_str() {
                        "repository" => MemoryExportScope::Repository,
                        "graph" => MemoryExportScope::Graph,
                        _ => return Err(serde::de::Error::custom("invalid memory export scope")),
                    });
                }
                "graph_hash" => request.graph_hash = Some(value),
                _ => return Err(serde::de::Error::custom("unknown memory export filter")),
            }
        }
        Ok(request)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, JsonSchema)]
pub struct MemoryExportLesson {
    pub id: String,
    pub revision: u64,
    pub scope: MemoryExportScope,
    #[serde(deserialize_with = "nullable")]
    #[schemars(required, schema_with = "nullable_schema::<String>")]
    pub repository_id: Option<String>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(required, schema_with = "nullable_schema::<String>")]
    pub repository: Option<String>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(required, schema_with = "nullable_schema::<String>")]
    pub graph_hash: Option<String>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(required, schema_with = "nullable_schema::<String>")]
    pub node_id: Option<String>,
    pub title: String,
    pub recommendation: String,
    #[serde(deserialize_with = "nullable")]
    #[schemars(required, schema_with = "nullable_schema::<u64>")]
    pub created_at: Option<u64>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(required, schema_with = "nullable_schema::<u64>")]
    pub updated_at: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
pub struct MemoryExportResponse {
    pub format_version: u32,
    pub lessons: Vec<MemoryExportLesson>,
}

impl<'de> Deserialize<'de> for MemoryExportResponse {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Response {
            format_version: u32,
            lessons: Vec<MemoryExportLesson>,
        }
        let value = unique_json::UniqueJson::deserialize(decoder)?;
        if !value.0.is_object()
            || value
                .0
                .get("lessons")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|lessons| lessons.iter().any(|lesson| !lesson.is_object()))
        {
            return Err(serde::de::Error::custom(
                "invalid memory export response shape",
            ));
        }
        let wire: Response = serde_json::from_value(value.0)
            .map_err(|_| serde::de::Error::custom("invalid memory export response"))?;
        Ok(Self {
            format_version: wire.format_version,
            lessons: wire.lessons,
        })
    }
}

impl Default for MemoryExportResponse {
    fn default() -> Self {
        Self {
            format_version: MEMORY_EXPORT_FORMAT_VERSION,
            lessons: Vec::new(),
        }
    }
}

/// Native GitHub owner/name grammar. It accepts no URL, credentials or filesystem locator.
#[must_use]
pub fn valid_memory_repository_name(value: &str) -> bool {
    value.len() <= 255 && valid_github_repository(value)
}

/// The native GitHub source grammar, also used by source admission.
#[must_use]
pub fn valid_github_repository(value: &str) -> bool {
    let Some((owner, name)) = value.split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && !name.is_empty()
        && !matches!(owner, "." | "..")
        && !matches!(name, "." | "..")
        && !name.contains('/')
        && value.len() <= 256
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
}

#[must_use]
pub fn valid_memory_key(value: &str, maximum: usize) -> bool {
    !value.is_empty()
        && value.len() <= maximum
        && !matches!(value, "." | "..")
        && !["github_pat_", "ghp_", "sk-proj-"]
            .iter()
            .any(|token| value.contains(token))
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:/@+-".contains(&b))
}

#[must_use]
pub fn valid_memory_repository_id(value: &str) -> bool {
    valid_memory_key(value, 256) && !value.contains("://") && !value.contains('@')
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl MemoryExportRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.repository.is_some() && self.repository_id.is_some() {
            return Err("repository and repository_id are mutually exclusive");
        }
        if self
            .repository
            .as_deref()
            .is_some_and(|v| !valid_memory_repository_name(v))
        {
            return Err("repository must be a GitHub owner/name");
        }
        if self
            .repository_id
            .as_deref()
            .is_some_and(|v| !valid_memory_repository_id(v))
        {
            return Err("invalid repository_id");
        }
        if self.graph_hash.as_deref().is_some_and(|v| !valid_hash(v)) {
            return Err("graph_hash must be lowercase SHA-256");
        }
        if self.graph_hash.is_some() && self.scope == Some(MemoryExportScope::Repository) {
            return Err("graph_hash conflicts with repository scope");
        }
        Ok(())
    }

    #[must_use]
    pub fn matches(&self, lesson: &MemoryExportLesson) -> bool {
        self.scope.is_none_or(|scope| scope == lesson.scope)
            && self
                .graph_hash
                .as_ref()
                .is_none_or(|hash| lesson.graph_hash.as_ref() == Some(hash))
            && self
                .repository_id
                .as_ref()
                .is_none_or(|id| lesson.repository_id.as_ref() == Some(id))
            && self
                .repository
                .as_ref()
                .is_none_or(|name| lesson.repository.as_ref() == Some(name))
    }
}

impl MemoryExportLesson {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_memory_key(&self.id, 96) || self.revision == 0 || self.revision > i64::MAX as u64
        {
            return Err("invalid memory export identity or revision");
        }
        if self
            .repository_id
            .as_deref()
            .is_some_and(|v| !valid_memory_repository_id(v))
            || self
                .repository
                .as_deref()
                .is_some_and(|v| !valid_memory_repository_name(v))
            || (self.repository.is_some() && self.repository_id.is_none())
        {
            return Err("invalid memory export repository");
        }
        match self.scope {
            MemoryExportScope::Repository
                if self.repository_id.is_some()
                    && self.graph_hash.is_none()
                    && self.node_id.is_none() => {}
            MemoryExportScope::Graph
                if self.graph_hash.as_deref().is_some_and(valid_hash)
                    && self
                        .node_id
                        .as_deref()
                        .is_some_and(|v| valid_memory_key(v, 128)) => {}
            _ => return Err("inconsistent memory export scope"),
        }
        for (text, limit) in [(&self.title, 96), (&self.recommendation, 640)] {
            if text.is_empty()
                || text.len() > limit
                || text.trim() != text
                || text.chars().any(char::is_control)
            {
                return Err("invalid memory export text");
            }
        }
        if [self.created_at, self.updated_at]
            .into_iter()
            .flatten()
            .any(|v| v == 0 || v > i64::MAX as u64)
        {
            return Err("invalid memory export timestamp");
        }
        Ok(())
    }
}

impl MemoryExportResponse {
    pub fn validate(&self, request: &MemoryExportRequest) -> Result<(), &'static str> {
        request.validate()?;
        if self.format_version != MEMORY_EXPORT_FORMAT_VERSION
            || self.lessons.len() > MAX_MEMORY_EXPORT_LESSONS
        {
            return Err("unsupported or oversized memory export");
        }
        let mut previous: Option<&str> = None;
        let mut repository_id = None;
        for lesson in &self.lessons {
            lesson.validate()?;
            if !request.matches(lesson) || previous.is_some_and(|id| id >= lesson.id.as_str()) {
                return Err("memory export ordering or filter mismatch");
            }
            if request.repository.is_some() {
                if repository_id.is_some_and(|id| lesson.repository_id.as_deref() != Some(id)) {
                    return Err("ambiguous memory export repository");
                }
                repository_id = lesson.repository_id.as_deref();
            }
            previous = Some(&lesson.id);
        }
        if serde_json::to_vec(self)
            .map_err(|_| "invalid memory export JSON")?
            .len()
            > MAX_MEMORY_EXPORT_RESPONSE_BYTES
        {
            return Err("oversized memory export");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
