//! Portable declarations for controller-owned invocations. A launch can select only a
//! declared pair. Runtime input cannot supply an arbitrary repository or credentials.
use crate::{FieldName, RunLaunchName, RunProfileName};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const HANDOFF_WORKER_REF: &str = "builtin.run.handoff@1";
pub const TRIGGER_WORKER_REF: &str = "builtin.run.trigger@1";

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunRelationship {
    Handoff,
    Trigger,
}

impl RunRelationship {
    #[must_use]
    pub fn from_worker(worker: &str) -> Option<Self> {
        match worker {
            HANDOFF_WORKER_REF => Some(Self::Handoff),
            TRIGGER_WORKER_REF => Some(Self::Trigger),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LaunchChoice {
    pub profile: RunProfileName,
    pub environment: RunLaunchName,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum LaunchWorkspace {
    Fresh,
    ParentCheckout {
        #[serde(default, rename = "returnChanges")]
        return_changes: bool,
    },
    Repository {
        repository: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
    },
}

impl LaunchWorkspace {
    #[must_use]
    pub const fn returns_changes(&self) -> bool {
        matches!(
            self,
            Self::ParentCheckout {
                return_changes: true
            }
        )
    }
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunLaunch {
    pub profile: RunProfileName,
    pub environment: RunLaunchName,
    pub workspace: LaunchWorkspace,
    /// Additional choices. The default pair is always allowed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<LaunchChoice>,
    /// Named final artifacts to bind as filepaths on return.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub artifacts: BTreeSet<FieldName>,
}

impl RunLaunch {
    pub fn candidates(&self) -> impl Iterator<Item = (&RunProfileName, &RunLaunchName)> {
        std::iter::once((&self.profile, &self.environment))
            .chain(self.choices.iter().map(|c| (&c.profile, &c.environment)))
    }
}
