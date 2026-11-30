use super::*;

#[cfg(unix)]
#[tokio::test]
async fn checkpoint_conversation_moves_between_empty_homes_and_workspaces() {
    crate::harnesses::conversation_tests::exercise("opencode").await;
}

#[test]
fn checkpoint_file_layout_is_portable() {
    crate::native_v2_runner::conversations::layout_tests::roundtrip(|home, _| layout(&home), FILE);
}

#[test]
fn legacy_database_files_cannot_be_imported() {
    use crate::native_v2_runner::conversations::{
        capture, ConversationMetadata, ConversationSource, ConversationSources,
    };
    use crate::native_v2_contract::NodeInstanceId;
    use openengine_cluster_protocol::NodeName;
    use openengine_cluster_testkit::assertions::AssertValue;
    let source = tempfile::tempdir().assert_value();
    std::fs::write(source.path().join("opencode.db"), b"old database").assert_value();
    let old = ConversationSource::new(
        ConversationMetadata {
            harness: "opencode".into(),
            id: "old-session".into(),
            usage: None,
        },
        source.path().to_owned(),
        vec!["opencode.db".into()],
    );
    let node = NodeName::new("worker").assert_value();
    let instance = NodeInstanceId::new(1).assert_value();
    let saved = capture(ConversationSources::from([(
        instance,
        (node.clone(), Ok(old.clone())),
    )]));
    let checkpoint = saved.files.assert_value();
    // The initial inventory also rejects an old snapshot for a node never visited after resume.
    assert!(checkpoint.conversation(instance, &node).is_err());
    let home = tempfile::tempdir().assert_value();
    assert!(layout(home.path()).restore(&old, None).is_err());
    assert_eq!(std::fs::read_dir(home.path()).assert_value().count(), 0);
}
