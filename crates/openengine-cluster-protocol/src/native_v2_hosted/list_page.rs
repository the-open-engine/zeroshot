//! Bounded native hosted inventory, independent of OECP and the legacy hosted list.

use serde::{Deserialize, Deserializer, Serialize};

use super::HostedRunStatusResult;

pub const HOSTED_RUN_LIST_PAGE_KIND: &str = "zeroshot.hosted-run-list-page/v1";
pub const HOSTED_RUN_LIST_PAGE_ROUTE: &str = "/native-v2/run-list-page";
pub const HOSTED_RUN_LIST_DEFAULT_LIMIT: u32 = 20;
pub const HOSTED_RUN_LIST_MAX_LIMIT: u32 = 50;
pub const HOSTED_RUN_LIST_MAX_CURSOR_BYTES: usize = 512;
pub const HOSTED_RUN_LIST_MAX_QUERY_BYTES: usize = 1_024;
pub const HOSTED_RUN_LIST_MAX_RESPONSE_BYTES: usize = 262_144;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetHostedRunListPageDiscovery {
    pub kind: String,
    pub route: String,
}

// Invalid optional discovery must disable only listing, leaving other operations usable.
pub(crate) fn deserialize_list_page_capability<'de, D: Deserializer<'de>>(
    decoder: D,
) -> Result<Option<TargetHostedRunListPageDiscovery>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Advertisement {
        Valid(TargetHostedRunListPageDiscovery),
        Invalid(serde::de::IgnoredAny),
    }
    Ok(match Advertisement::deserialize(decoder)? {
        Advertisement::Valid(value) => Some(value),
        Advertisement::Invalid(_) => None,
    })
}

/// CLI selection for one hosted page. Local and direct inventory accept only the default.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostedRunListPageParams {
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

impl HostedRunListPageParams {
    #[must_use]
    pub fn is_explicit(&self) -> bool {
        self.limit.is_some() || self.cursor.is_some()
    }

    #[must_use]
    pub fn effective_limit(&self) -> u32 {
        self.limit.unwrap_or(HOSTED_RUN_LIST_DEFAULT_LIMIT)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=HOSTED_RUN_LIST_MAX_LIMIT).contains(&self.effective_limit()) {
            return Err("hosted list limit must be between 1 and 50");
        }
        if self
            .cursor
            .as_deref()
            .is_some_and(|cursor| !valid_hosted_run_list_cursor(cursor))
        {
            return Err(
                "hosted list cursor must contain 1–512 ASCII base64url characters without padding",
            );
        }
        Ok(())
    }
}

#[must_use]
pub fn valid_hosted_run_list_cursor(cursor: &str) -> bool {
    !cursor.is_empty()
        && cursor.len() <= HOSTED_RUN_LIST_MAX_CURSOR_BYTES
        && cursor
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HostedRunListPageResult {
    #[schemars(length(max = 50))]
    pub runs: Vec<HostedRunStatusResult>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_cursor"
    )]
    #[schemars(
        with = "String",
        length(min = 1, max = 512),
        regex(pattern = "^[A-Za-z0-9_-]+$")
    )]
    pub next_cursor: Option<String>,
}

fn present_cursor<'de, D: Deserializer<'de>>(decoder: D) -> Result<Option<String>, D::Error> {
    let cursor = String::deserialize(decoder)?;
    if !valid_hosted_run_list_cursor(&cursor) {
        return Err(serde::de::Error::custom("invalid hosted list cursor"));
    }
    Ok(Some(cursor))
}

impl HostedRunListPageResult {
    /// Validate before exposing any entry; a bad page must never look like a complete inventory.
    pub fn validate(&self, params: &HostedRunListPageParams) -> Result<(), &'static str> {
        params.validate()?;
        if self.runs.len() > params.effective_limit() as usize {
            return Err("hosted run list page exceeds the requested limit");
        }
        if let Some(cursor) = &self.next_cursor {
            if !valid_hosted_run_list_cursor(cursor) {
                return Err("hosted run list page has an invalid cursor");
            }
            if self.runs.is_empty() || params.cursor.as_ref() == Some(cursor) {
                return Err("hosted run list page does not advance its cursor");
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        if self.runs.iter().any(|run| !ids.insert(&run.run_id)) {
            return Err("hosted run list page contains duplicate run IDs");
        }
        Ok(())
    }
}

impl From<crate::RunListResult> for HostedRunListPageResult {
    fn from(result: crate::RunListResult) -> Self {
        Self {
            runs: result.runs.into_iter().map(Into::into).collect(),
            next_cursor: None,
        }
    }
}
