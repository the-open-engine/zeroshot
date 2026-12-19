//! Optional, read-only World discovery. Routes are relative to the discovery origin.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const WORLD_READ_KIND: &str = "world.read/v1";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TargetWorldDiscovery {
    #[schemars(transform = world_kind)]
    pub kind: String,
    pub view: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_history: Option<String>,
}

impl TargetWorldDiscovery {
    /// No absolute URLs, network-path references, templates, queries, dot segments or encoded
    /// separators. IDs and cursors travel in query parameters encoded by the HTTP client.
    pub fn validate(&self) -> Result<(), crate::NativeV2RunValueError> {
        let routes = std::iter::once(&self.view)
            .chain(self.changes.iter())
            .chain(self.repository.iter())
            .chain(self.execution_history.iter());
        if self.kind != WORLD_READ_KIND
            || routes.into_iter().any(|route| {
                !route.starts_with('/')
                    || route.starts_with("//")
                    || route.len() > 2048
                    || !route
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/-_.~".contains(&b))
                    || route.split('/').any(|part| part == "." || part == "..")
            })
        {
            return Err(crate::NativeV2RunValueError("invalid World read discovery"));
        }
        Ok(())
    }
}

pub(super) fn deserialize_capability<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Option<TargetWorldDiscovery>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(decoder)?;
    let Some(value) = value else {
        return Ok(None);
    };
    if value.get("kind").and_then(serde_json::Value::as_str) != Some(WORLD_READ_KIND) {
        return Ok(None);
    }
    let discovery: TargetWorldDiscovery =
        serde_json::from_value(value).map_err(serde::de::Error::custom)?;
    discovery.validate().map_err(serde::de::Error::custom)?;
    Ok(Some(discovery))
}

fn world_kind(schema: &mut schemars::Schema) {
    if let Some(object) = schema.as_object_mut() {
        object.insert("const".into(), WORLD_READ_KIND.into());
    }
}
