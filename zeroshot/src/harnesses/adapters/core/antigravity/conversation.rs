use std::io;
use std::path::{Path, PathBuf};

use crate::native_v2_runner::conversations::{ConversationFormat, ConversationLayout, select_files};

pub(super) const FORMAT: ConversationFormat = ConversationFormat::new("antigravity");

pub(super) fn layout(home: &Path) -> ConversationLayout {
    ConversationLayout {
        format: FORMAT,
        storage: home.join(".gemini/antigravity-cli"),
        select,
        // Antigravity resumes a conversation by its ID from any working directory.
        relocate: None,
    }
}

/// A conversation is its database, with any journal beside it, and its artifact directory.
fn select(root: &Path, id: &str) -> io::Result<Vec<PathBuf>> {
    let database = format!("{id}.db");
    let artifacts = Path::new("brain").join(id);
    select_files(
        root,
        |name| {
            name == Path::new("conversations")
                || name == Path::new("brain")
                || name.starts_with(&artifacts)
        },
        |name| {
            name.starts_with(&artifacts)
                || (name.parent() == Some(Path::new("conversations"))
                    && name
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with(&database)))
        },
    )
}

#[cfg(test)]
#[path = "tests/conversation.rs"]
mod tests;
