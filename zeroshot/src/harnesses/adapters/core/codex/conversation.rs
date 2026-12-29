use std::io;
use std::path::{Path, PathBuf};
use crate::native_v2_runner::conversations::{ConversationFormat, ConversationLayout, select_files};

pub(super) const FORMAT: ConversationFormat = ConversationFormat {
    harness: "codex",
    check: |source| {
        source
            .metadata
            .usage
            .is_some()
            .then_some(())
            .ok_or("Codex cumulative usage baseline is unavailable for the checkpoint turn")
    },
};

pub(crate) fn layout(home: PathBuf) -> ConversationLayout {
    ConversationLayout {
        format: FORMAT,
        storage: home.join("sessions"),
        select,
        relocate: None,
    }
}
fn select(root: &Path, id: &str) -> io::Result<Vec<PathBuf>> {
    let suffix = format!("-{id}.jsonl");
    select_files(
        root,
        |_| true,
        |name| {
            name.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(&suffix))
        },
    )
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
