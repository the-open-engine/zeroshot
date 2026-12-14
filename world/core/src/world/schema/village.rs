//! Separate HTTP contract, generated alongside the snapshot artifacts.
use super::generate::http_artifacts;
use crate::repo::village::wire::VillageResponse;
use std::collections::BTreeMap;

pub(super) fn artifacts() -> std::io::Result<BTreeMap<String, String>> {
    http_artifacts::<VillageResponse<'static>>("VillageResponse", "village")
}
