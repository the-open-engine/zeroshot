use std::io;
use std::path::{Path, PathBuf};
use crate::native_v2_runner::conversations::{ConversationFormat, ConversationLayout, select_files};

pub(super) const FORMAT: ConversationFormat = ConversationFormat::new("copilot");

pub(super) fn layout(home: PathBuf) -> ConversationLayout {
    ConversationLayout {
        format: FORMAT,
        storage: home.join("session-state"),
        select,
        relocate: None,
    }
}
fn select(root: &Path, id: &str) -> io::Result<Vec<PathBuf>> {
    select_files(root, |_| true, |name| name.starts_with(id))
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
