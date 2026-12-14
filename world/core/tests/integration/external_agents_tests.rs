use crate::common::{NOW, folder, repo, write};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};
use tempfile::tempdir;
use zeroshot_world_core::agents::*;
use zeroshot_world_core::cache_io::iso_ms;

#[path = "external/descriptor_identity.rs"]
mod descriptor_identity;
