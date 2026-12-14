use super::Format;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Style {
    pub color: String,
    pub cloak: String,
    pub glow: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Transcript {
    pub root: String,
    pub pattern: String,
    pub key: String,
    pub root_env: String,
    pub metadata_root: String,
    /// Optional local SQLite store of generated conversation titles, keyed by session.
    pub titles: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Descriptor {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub order: u32,
    pub format: Format,
    #[serde(default)]
    pub transcript: Transcript,
    pub style: Style,
}

impl Descriptor {
    pub fn public(&self) -> Value {
        json!({"id":self.id,"name":self.name,"label":self.label,"style":self.style,"models":self.models})
    }
    pub fn agent_style(&self) -> Value {
        json!({"name":self.label,"color":self.style.color,"cloak":self.style.cloak,"glow":self.style.glow})
    }
    pub fn decorate(&self, row: &mut Value) {
        row["harness"] = json!(self.id);
        row["label"] = json!(self.label);
        row["harnessStyle"] = self.agent_style();
    }
}
