use std::path::PathBuf;

use openengine_cluster_testkit::assertions::AssertValue;

use crate::native_v2_candidate::test_support::TestDirectory;

#[test]
fn a_conversation_is_its_database_and_its_artifacts() {
    let home = TestDirectory::new("antigravity-conversation");
    let layout = super::layout(home.path());
    assert_eq!(layout.storage, home.child(".gemini/antigravity-cli"));
    for file in [
        "conversations/c-1.db",
        "conversations/c-1.db-wal",
        "conversations/c-10.db",
        "conversations/other.db",
        "brain/c-1/.system_generated/logs/transcript_full.jsonl",
        "brain/c-10/scratch/note.md",
        "settings.json",
        "conversation_summaries.db",
    ] {
        let path = layout.storage.join(file);
        std::fs::create_dir_all(path.parent().assert_value()).assert_value();
        std::fs::write(path, "").assert_value();
    }
    let mut selected = (layout.select)(&layout.storage, "c-1").assert_value();
    selected.sort();
    assert_eq!(
        selected,
        [
            "brain/c-1/.system_generated/logs/transcript_full.jsonl",
            "conversations/c-1.db",
            "conversations/c-1.db-wal",
        ]
        .map(PathBuf::from)
    );
}
