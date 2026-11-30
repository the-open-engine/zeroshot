use super::*;
use openengine_cluster_protocol::{NodeName, RunId};
use openengine_cluster_testkit::assertions::AssertValue;
use crate::native_v2_contract::{NodeInstanceId, RuntimeLane};
use crate::native_v2_runner::{
    NativeNodeRunner, NodeRunner,
    conversations::{
        capture, ConversationMetadata, ConversationSource, ConversationSources, layout_tests,
        test_support::history,
    },
};

#[cfg(unix)]
#[tokio::test]
async fn checkpoint_conversation_moves_between_empty_homes_and_workspaces() {
    crate::harnesses::conversation_tests::exercise("opencode").await;
}

#[test]
fn checkpoint_file_layout_is_portable() {
    layout_tests::roundtrip(|home, _| layout(&home), FILE);
}

fn checkpoint_runner(workspace: &Path) -> NativeNodeRunner {
    use crate::harnesses::{HarnessBuildContext, HarnessHost, HarnessRegistry};
    use crate::native_v2_candidate::{build_local_native_v2_candidate, NativeV2CandidateConfig};

    let mut admitted = crate::native_v2_runner::test_support::admitted();
    let node = NodeName::new("looped").assert_value();
    let Some(NodeRuntimeBinding::Agent { lane, .. }) = admitted.runtime.nodes.get_mut(&node) else {
        panic!("expected an agent");
    };
    *lane = Some(RuntimeLane::new("opencode", "openai").assert_value());
    let registry = HarnessRegistry::local();
    let lanes = admitted
        .runtime
        .lanes()
        .into_iter()
        .map(|lane| {
            registry
                .configure(HarnessBuildContext {
                    runtime_home: workspace.join(lane.harness_name()),
                    executable: workspace.join("unused-provider"),
                    lane,
                    workspace: workspace.into(),
                    prefix_arguments: Vec::new(),
                    search_path: std::env::var("PATH").assert_value(),
                    base_environment: Default::default(),
                    host: HarnessHost::Local {
                        home: None,
                        environment: Default::default(),
                    },
                })
                .assert_value()
        })
        .collect();
    build_local_native_v2_candidate(
        &admitted,
        NativeV2CandidateConfig {
            lanes,
            workspace: workspace.into(),
            active_memory: None,
            delivery: None,
            comment_delivery: None,
        },
    )
    .assert_value()
}

#[tokio::test]
async fn successor_retains_only_the_admitted_nodes_portable_checkpoint() {
    let workspace = tempfile::tempdir().assert_value();
    let runner = checkpoint_runner(workspace.path());
    let root = tempfile::tempdir().assert_value();
    std::fs::write(root.path().join(FILE), b"portable session").assert_value();
    std::fs::write(root.path().join("opencode.db"), b"private database").assert_value();
    let cases = [
        ("looped", vec![FILE], true),
        ("looped", vec!["opencode.db"], false),
        ("looped", vec![FILE, "opencode.db"], false),
        // This node inherits the run's Codex lane.
        ("slow_reuse", vec![FILE], false),
    ];
    let mut saved = ConversationSources::new();
    let mut executions = Vec::new();
    for (index, (name, files, _)) in cases.iter().enumerate() {
        let instance = NodeInstanceId::new(index as u64 + 1).assert_value();
        executions.extend(history(name, instance));
        saved.insert(
            instance,
            (
                NodeName::new(*name).assert_value(),
                Ok(ConversationSource::new(
                    ConversationMetadata {
                        harness: "opencode".into(),
                        id: "old-session".into(),
                        usage: layout_tests::usage(),
                    },
                    root.path().into(),
                    files.iter().map(PathBuf::from).collect(),
                )),
            ),
        );
    }
    runner
        .restore_conversations(&executions, capture(saved).files)
        .await;
    let next = runner
        .capture_conversations(&RunId::new("unvisited"))
        .await
        .files
        .assert_value();
    for (index, (name, _, expected)) in cases.iter().enumerate() {
        let instance = NodeInstanceId::new(index as u64 + 1).assert_value();
        assert_eq!(
            next.conversation(instance, &NodeName::new(*name).assert_value())
                .is_ok(),
            *expected
        );
    }
}
