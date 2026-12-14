//! Keep the same wire contract on platforms without a linked import graph engine.
//! The player already falls back to folders when dependency data is unavailable.
#[path = "wire.rs"]
pub(crate) mod wire;

use std::sync::Arc;
use wire::ImportResponse;

#[derive(Default)]
pub(crate) struct Imports;

impl Imports {
    pub(crate) fn graph(&self, _root: &str, _commit: &str) -> Arc<ImportResponse> {
        Arc::new(ImportResponse::unavailable(
            "The Dependencies layout requires macOS or Linux. Showing folders instead.",
        ))
    }

    pub(crate) fn get(&self, root: &str, commit: &str) -> axum::body::Bytes {
        self.graph(root, commit).bytes()
    }
}
