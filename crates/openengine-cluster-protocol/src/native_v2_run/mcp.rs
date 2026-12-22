//! Portable MCP declarations contain only connection keys and raw, upstream tool names.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::{de, Deserialize, Deserializer, Serialize};
use crate::{ConnectionKey, NativeV2RunValueError, NodeName, NodeRuntimeBinding, RuntimePlan};

/// An explicit wildcard includes tools added after authoring.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum McpTools {
    All(AllTools),
    Selected(ToolNames),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub enum AllTools {
    #[serde(rename = "*")]
    All,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ToolNames(BTreeSet<String>);

impl McpTools {
    pub const ALL: Self = Self::All(AllTools::All);

    pub fn selected(names: Vec<String>) -> Result<Self, NativeV2RunValueError> {
        if names.is_empty() || names.len() > 1024 {
            return Err(NativeV2RunValueError(
                "MCP selection must contain 1 to 1024 tools",
            ));
        }
        let mut unique = BTreeSet::new();
        for name in names {
            if name.is_empty()
                || name.len() > 128
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
            {
                return Err(NativeV2RunValueError("invalid MCP tool name"));
            }
            if !unique.insert(name) {
                return Err(NativeV2RunValueError("duplicate MCP tool name"));
            }
        }
        Ok(Self::Selected(ToolNames(unique)))
    }

    #[must_use]
    pub fn names(&self) -> Option<&BTreeSet<String>> {
        match self {
            Self::All(_) => None,
            Self::Selected(names) => Some(&names.0),
        }
    }

    #[must_use]
    pub fn permits(&self, name: &str) -> bool {
        self.names().is_none_or(|names| names.contains(name))
    }
}

impl<'de> Deserialize<'de> for McpTools {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            All(String),
            Names(Vec<String>),
        }
        match Wire::deserialize(d)? {
            Wire::All(star) if star == "*" => Ok(Self::ALL),
            Wire::Names(names) => Self::selected(names).map_err(de::Error::custom),
            _ => Err(de::Error::custom(
                "use an explicit '*' or exact MCP tool names",
            )),
        }
    }
}

/// Per-agent server selection, independent from environment field grants.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct DeclaredMcp(BTreeMap<ConnectionKey, McpTools>);

impl DeclaredMcp {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn as_map(&self) -> &BTreeMap<ConnectionKey, McpTools> {
        &self.0
    }

    pub fn new(
        entries: impl IntoIterator<Item = (ConnectionKey, McpTools)>,
    ) -> Result<Self, NativeV2RunValueError> {
        let mut selection = Self::default();
        for (key, tools) in entries {
            selection.add(key, tools)?;
        }
        Ok(selection)
    }

    fn add(&mut self, key: ConnectionKey, tools: McpTools) -> Result<(), NativeV2RunValueError> {
        if self.0.len() >= super::MAX_DECLARED_CONNECTIONS {
            return Err(NativeV2RunValueError("too many MCP servers"));
        }
        if self.0.insert(key, tools).is_some() {
            return Err(NativeV2RunValueError("duplicate MCP server"));
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for DeclaredMcp {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = DeclaredMcp;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("MCP connection keys mapped to tool selections")
            }
            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut selection = DeclaredMcp::default();
                while let Some((key, tools)) = map.next_entry()? {
                    selection.add(key, tools).map_err(de::Error::custom)?;
                }
                Ok(selection)
            }
        }
        d.deserialize_map(Visitor)
    }
}

impl JsonSchema for DeclaredMcp {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "DeclaredMcp".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type":"object","maxProperties":64,
            "additionalProperties":{"oneOf":[{"const":"*"},{"type":"array","uniqueItems":true,
                "minItems":1,"maxItems":1024,"items":{"type":"string","pattern":"^[A-Za-z0-9_.-]{1,128}$"}}]}
        })
    }
}

pub type McpRequirements = BTreeMap<NodeName, DeclaredMcp>;

impl NodeRuntimeBinding {
    #[must_use]
    pub fn mcp(&self) -> &DeclaredMcp {
        static EMPTY: DeclaredMcp = DeclaredMcp(BTreeMap::new());
        match self {
            Self::Agent { mcp, .. } => mcp,
            _ => &EMPTY,
        }
    }
}

impl RuntimePlan {
    /// Project after import and uniform expansion. Never union tool lists across agents.
    #[must_use]
    pub fn mcp_requirements(&self) -> McpRequirements {
        self.nodes
            .iter()
            .filter(|(_, b)| !b.mcp().is_empty())
            .map(|(name, b)| (name.clone(), b.mcp().clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests;
