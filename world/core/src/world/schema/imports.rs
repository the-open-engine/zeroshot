//! Exact import graph HTTP contract.
use super::generate::http_artifacts;
use crate::repo::connections::imports::wire::ImportResponse;
use std::collections::BTreeMap;

pub(super) fn artifacts() -> std::io::Result<BTreeMap<String, String>> {
    http_artifacts::<ImportResponse>("ImportResponse", "imports")
}
