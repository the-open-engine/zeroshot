use std::fs;
use std::path::{Path, PathBuf};

use openengine_cluster_protocol::NodeName;
use openengine_cluster_testkit::assertions::AssertValue;

use crate::native_v2_candidate::test_support::TestDirectory;
use crate::native_v2_contract::NodeInstanceId;
use crate::native_v2_runner::conversations::{
    ConversationMetadata, ConversationSources, MAX_CONVERSATION_BYTES, capture,
};

fn metadata() -> ConversationMetadata {
    ConversationMetadata {
        harness: "antigravity".to_owned(),
        id: "c-1".to_owned(),
        usage: None,
    }
}

fn write(root: &Path, name: &str, bytes: &[u8]) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().assert_value()).assert_value();
    fs::write(path, bytes).assert_value();
}

#[test]
fn a_conversation_is_its_database_and_its_artifacts() {
    let home = TestDirectory::new("antigravity-conversation");
    let layout = super::layout(home.path());
    assert_eq!(layout.storage, home.child(".gemini/antigravity-cli"));
    for file in [
        "conversations/c-1.db",
        "conversations/c-1.db-wal",
        "conversations/c-1.db-shm",
        "conversations/c-1.db-journal",
        "conversations/c-1.db.backup",
        "conversations/c-10.db",
        "conversations/other.db",
        "conversations/nested/c-1.db",
        "conversations/c-1.db-directory/unrelated",
        "brain/c-1/.system_generated/logs/transcript_full.jsonl",
        "brain/c-10/scratch/note.md",
        "settings.json",
        "conversation_summaries.db",
    ] {
        write(&layout.storage, file, b"");
    }
    assert_eq!(
        (layout.select)(&layout.storage, "c-1").assert_value(),
        [
            "brain/c-1/.system_generated/logs/transcript_full.jsonl",
            "conversations/c-1.db",
            "conversations/c-1.db-journal",
            "conversations/c-1.db-shm",
            "conversations/c-1.db-wal",
            "conversations/c-1.db.backup",
        ]
        .map(PathBuf::from)
    );
}

#[test]
fn missing_optional_storage_branches_are_allowed() {
    for names in [
        vec![],
        vec!["conversations/c-1.db"],
        vec!["brain/c-1/artifact"],
    ] {
        let home = TestDirectory::new("antigravity-missing-branches");
        let layout = super::layout(home.path());
        for name in &names {
            write(&layout.storage, name, b"conversation");
        }
        assert_eq!(
            (layout.select)(&layout.storage, "c-1").assert_value(),
            names.iter().map(PathBuf::from).collect::<Vec<_>>()
        );
    }
}

#[test]
fn unrelated_history_does_not_limit_capture_or_restore() {
    let home = TestDirectory::new("antigravity-large-history");
    let root = home.path().canonicalize().assert_value();
    let before = super::layout(&root.join("before"));
    let after = super::layout(&root.join("after"));
    let names = [
        "brain/c-1/.system_generated/logs/transcript_full.jsonl",
        "conversations/c-1.db",
        "conversations/c-1.db-journal",
        "conversations/c-1.db-shm",
        "conversations/c-1.db-wal",
    ];
    for name in names {
        write(&before.storage, name, name.as_bytes());
    }
    let history = before.storage.join("brain/c-10");
    fs::create_dir_all(&history).assert_value();
    // Exceed the production entry limit using only another conversation's directories.
    for index in 0..=65_536 {
        fs::create_dir(history.join(index.to_string())).assert_value();
    }
    write(&history, "keep", b"other conversation");
    // Neither nested database directories nor other provider state are traversed.
    let deep = std::iter::repeat_n("x", 65).collect::<PathBuf>();
    for branch in ["conversations/nested", "settings-cache"] {
        fs::create_dir_all(before.storage.join(branch).join(&deep)).assert_value();
    }
    let instance = NodeInstanceId::new(1).assert_value();
    let node = NodeName::new("worker").assert_value();
    let saved = capture(ConversationSources::from([(
        instance,
        (node.clone(), before.capture(metadata())),
    )]));
    assert!(saved.notices.is_empty(), "{:?}", saved.notices);
    let files = saved.files.assert_value();
    let source = files.conversation(instance, &node).assert_value();
    assert_eq!(source.files, names.map(PathBuf::from));

    fs::create_dir_all(after.storage.join("brain")).assert_value();
    let history_after = after.storage.join("brain/c-10");
    fs::rename(history, &history_after).assert_value();
    write(&after.storage, "conversations/c-10.db", b"other database");
    write(&after.storage, "settings.json", b"settings");
    write(&after.storage, "conversations/c-1.db", b"later turn");
    write(&after.storage, "brain/c-1/stale", b"later artifact");
    fs::remove_dir_all(root.join("before")).assert_value();
    after.restore(&source, None).assert_value();
    for name in names {
        assert_eq!(
            fs::read(after.storage.join(name)).assert_value(),
            name.as_bytes()
        );
    }
    assert!(!after.storage.join("brain/c-1/stale").exists());
    assert_eq!(
        fs::read(history_after.join("keep")).assert_value(),
        b"other conversation"
    );
    assert_eq!(
        fs::read(after.storage.join("conversations/c-10.db")).assert_value(),
        b"other database"
    );
    assert_eq!(
        fs::read(after.storage.join("settings.json")).assert_value(),
        b"settings"
    );

    // The same directory count must still be refused when it belongs to this conversation.
    fs::rename(history_after, after.storage.join("brain/c-1/too-many")).assert_value();
    let refused = capture(ConversationSources::from([(
        instance,
        (node.clone(), after.capture(metadata())),
    )]));
    assert_eq!(
        refused.notices,
        [(node, "conversation directory is too large")]
    );
    assert!(!refused.files.assert_value().directory().join("1").exists());
}

#[test]
fn capture_reports_fixed_refusal_reasons_without_local_paths() {
    for (case, reason) in [
        ("depth", "conversation storage is too deeply nested"),
        ("size", "conversation exceeds the 1 GiB cap"),
        ("io", "provider conversation layout cannot be captured"),
    ] {
        let home = TestDirectory::new("antigravity-capture-refusals");
        let root = home.path().canonicalize().assert_value();
        let mut layout = super::layout(&root);
        write(&layout.storage, "conversations/c-1.db", b"database");
        match case {
            "depth" => {
                let deep = std::iter::repeat_n("x", 63).collect::<PathBuf>();
                fs::create_dir_all(layout.storage.join("brain/c-1").join(deep)).assert_value();
            }
            "size" => fs::File::options()
                .write(true)
                .open(layout.storage.join("conversations/c-1.db"))
                .assert_value()
                .set_len(MAX_CONVERSATION_BYTES + 1)
                .assert_value(),
            "io" => {
                layout.select = |root, _| {
                    Err(std::io::Error::other(format!(
                        "private path: {}",
                        root.display()
                    )))
                }
            }
            _ => unreachable!(),
        }
        let node = NodeName::new("worker").assert_value();
        let refused = capture(ConversationSources::from([(
            NodeInstanceId::new(1).assert_value(),
            (node.clone(), layout.capture(metadata())),
        )]));
        assert_eq!(refused.notices, [(node, reason)], "{case}");
        assert!(!refused.files.assert_value().directory().join("1").exists());
    }
}

#[cfg(unix)]
#[test]
fn selected_links_are_refused_without_following_them() {
    for name in [
        "brain/c-1",
        "brain/c-1/artifact",
        "conversations/c-1.db",
        "conversations/c-1.db-wal",
    ] {
        let home = TestDirectory::new("antigravity-conversation-link");
        let layout = super::layout(home.path());
        let outside = home.child("outside");
        fs::create_dir(&outside).assert_value();
        write(&outside, "secret", b"private bytes");
        let link = layout.storage.join(name);
        fs::create_dir_all(link.parent().assert_value()).assert_value();
        std::os::unix::fs::symlink(&outside, link).assert_value();
        assert_eq!(
            layout.capture(metadata()).err(),
            Some("conversation contains a non-file entry"),
            "{name}"
        );
        assert_eq!(
            fs::read(outside.join("secret")).assert_value(),
            b"private bytes"
        );
    }
}
