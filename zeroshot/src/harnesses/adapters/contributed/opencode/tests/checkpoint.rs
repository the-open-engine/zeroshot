//! Native cross-workspace continuation using a localhost Anthropic fixture.

use super::*;
use crate::native_v2_candidate::test_support::TestDirectory;
use crate::native_v2_contract::NodeInstanceId;
use crate::native_v2_runner::conversations::{ConversationSources, capture};

async fn checkpoint_turn(adapter: &OpenCodeAdapter, invocation: DriverInvocation) -> bool {
    let (_cancel, control, mut durable) =
        crate::native_v2_runner::test_support::checkpoint_control();
    let observed = control.clone();
    let drain = tokio::spawn(async move { while durable.recv_output().await.is_ok() {} });
    tokio::time::timeout(
        std::time::Duration::from_secs(120),
        adapter.run(invocation, control),
    )
    .await
    .assert_value()
    .assert_value();
    let restored = observed.is_restored_conversation();
    drop(observed);
    drain.await.assert_value();
    restored
}

#[tokio::test]
#[ignore = "requires installed OpenCode 2.4 or newer; localhost provider and a dummy key only"]
async fn native_checkpoint_recalls_history_in_the_successor_workspace() {
    let (listener, endpoint) = lifecycle::listener().await;
    let (sender, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let (_gate, open) = tokio::sync::watch::channel(true);
    let server = tokio::spawn(lifecycle::provider(
        listener,
        lifecycle::Reply::Answer,
        sender,
        open,
    ));
    let fields = [
        ("ANTHROPIC_API_KEY", "checkpoint-dummy-key"),
        ("ANTHROPIC_BASE_URL", endpoint.as_str()),
    ];
    let previous = TestDirectory::new("opencode-checkpoint-first");
    let first = lifecycle::declared_node(&previous);
    let memory = "predecessor-only-6dd859e5";
    let mut first_turn = invocation(&fields);
    first_turn.host_context = Some(memory.into());
    let session = first_turn.session.clone();
    assert!(!checkpoint_turn(&first, first_turn).await);
    let source = session.conversation().await.assert_value();
    let id = source.metadata.id.clone();
    assert_eq!(
        source.files,
        [PathBuf::from(
            crate::native_v2_runner::conversations::OPENCODE_SESSION_EXPORT
        )]
    );
    let exported = std::fs::read_to_string(source.storage.join(&source.files[0])).assert_value();
    assert!(exported.contains(memory));
    assert!(!exported.contains("checkpoint-dummy-key"));
    let node = NodeName::new("agent").assert_value();
    let instance = NodeInstanceId::new(1).assert_value();
    let captured = capture(ConversationSources::from([(
        instance,
        (node.clone(), Ok(source)),
    )]));
    assert!(captured.notices.is_empty());
    let files = captured.files.assert_value();
    session.close().await;
    drop(first);
    drop(previous);

    let next = TestDirectory::new("opencode-checkpoint-second");
    let second = lifecycle::declared_node(&next);
    let mut next_turn = invocation(&fields);
    next_turn.host_context = Some("successor-only-9e732cf4".into());
    let session = next_turn.session.clone();
    assert!(
        session
            .restore_conversation(files.conversation(instance, &node).assert_value())
            .await
    );
    assert!(checkpoint_turn(&second, next_turn).await);
    let source = session.conversation().await.assert_value();
    assert_eq!(source.metadata.id, id);
    let cwd: String = rusqlite::Connection::open_with_flags(
        source.storage.join("opencode/data/opencode/opencode.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .assert_value()
    .query_row(
        "SELECT directory FROM session_v2 WHERE id=?1",
        [&id],
        |row| row.get(0),
    )
    .assert_value();
    assert_eq!(
        std::fs::canonicalize(cwd).assert_value(),
        second.config.workspace.canonicalize().assert_value()
    );
    let mut recalled = false;
    while let Ok(request) = requests.try_recv() {
        recalled |=
            request.body.contains(memory) && request.body.contains("successor-only-9e732cf4");
    }
    assert!(recalled, "the successor provider must see both turns");
    session.close().await;
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn failed_import_does_not_acknowledge_history_and_failed_export_cannot_reuse_it() {
    use crate::native_v2_runner::conversations::{
        ConversationMetadata, ConversationSource, OPENCODE_SESSION_EXPORT,
    };
    let previous = tempfile::tempdir().assert_value();
    std::fs::write(
        previous.path().join(OPENCODE_SESSION_EXPORT),
        r#"{"info":{"id":"ses_saved"},"messages":[]}"#,
    )
    .assert_value();
    let restored = ConversationSource::new(
        ConversationMetadata {
            harness: "opencode".into(),
            id: "ses_saved".into(),
            usage: None,
        },
        previous.path().to_owned(),
        vec![OPENCODE_SESSION_EXPORT.into()],
    );
    let directory = TestDirectory::new("opencode-checkpoint-fallback");
    let script = process::script(r#"{"response":null}"#).replacen(
        "#!/bin/sh",
        r#"#!/bin/sh
if [ "$1" = session ] && [ "$2" = import ]; then
  printf 'Imported session: different-id\n'
  exit 0
fi
if [ "$1" = session ] && [ "$2" = export ]; then
  if [ -e fail-export ]; then exit 1; fi
  printf '{"info":{"id":"ses_fixture"},"messages":[]}\n'
  exit 0
fi
for arg in "$@"; do [ "$arg" != ses_saved ] || exit 2; done"#,
        1,
    );
    let adapter = process::adapter(&directory, &script);
    let first = invocation(&[("ANTHROPIC_API_KEY", "dummy")]);
    let session = first.session.clone();
    assert!(session.restore_conversation(restored).await);
    assert!(!checkpoint_turn(&adapter, first.clone()).await);
    assert_eq!(
        session.conversation().await.assert_value().metadata.id,
        "ses_fixture"
    );

    std::fs::write(adapter.config.workspace.join("fail-export"), "").assert_value();
    assert!(!checkpoint_turn(&adapter, first).await);
    assert!(session.conversation().await.is_err());
    session.close().await;
}
