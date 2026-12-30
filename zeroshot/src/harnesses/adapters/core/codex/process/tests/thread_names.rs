use super::*;
use crate::native_v2_runner::DriverInvocation;
use openengine_cluster_protocol::{NodeName, RunId};

fn worker(instance: u64, execution: u64) -> DriverInvocation {
    let mut invocation = test_support::null_worker_invocation(
        test_support::request("private-owner", "worker", (instance, execution)),
        Arc::new(CodexSession::new()),
    );
    invocation.node.reference.public_run_id =
        Some(RunId::new("01960000-0000-7000-8000-00008f21a4bc"));
    invocation
}

async fn captured_names(mode: &str, invocation: DriverInvocation, resume: Option<&str>) -> Value {
    let directory = TestDirectory::new("codex-thread-name");
    let (_cancel, control, _durable) = test_support::control_with_capacity(16);
    let mut process = open_fixture(&directory, &control, mode).await;
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        exchange_turn(
            &mut process,
            "private prompt",
            &ProcessTurnContext {
                control: &control,
                session: &CodexSession::new(),
                resumed: resume.is_some(),
                resume,
                invocation: &invocation,
            },
            &mut vec![SECRET.to_owned(), "Hidden key".to_owned()],
        ),
    )
    .await
    .assert_value_with("naming must not block the turn")
    .assert_value();
    assert_eq!(output.final_message().assert_value(), "done");
    assert!(output.failure_message().is_none());
    assert_eq!(output.token_usage().assert_value().output_tokens.get(), 9);
    assert!(
        process
            .wait()
            .await
            .assert_value()
            .cleanup
            .proves_tree_empty()
    );
    serde_json::from_slice(&fs::read(directory.child("names")).assert_value()).assert_value()
}

fn expected(name: &str) -> Value {
    json!([{"id":6,"method":"thread/name/set","params":{"threadId":"settled-thread","name":name}}])
}

#[tokio::test]
async fn new_threads_distinguish_parallel_instances_and_executions() {
    let (left, right) = tokio::join!(
        captured_names("named", worker(1, 1), None),
        captured_names("named", worker(2, 1), None)
    );
    assert_eq!(left, expected("Zeroshot · 8f21a4bc · Worker · 1.1"));
    assert_eq!(right, expected("Zeroshot · 8f21a4bc · Worker · 2.1"));
    assert_eq!(
        captured_names("named", worker(2, 2), None).await,
        expected("Zeroshot · 8f21a4bc · Worker · 2.2")
    );
}

#[tokio::test]
async fn memory_titles_hide_reserved_identifiers_only_for_owned_helpers() {
    for (node, label, id) in [
        ("active_memory_graph", "Graph memory", 6_553_603),
        (
            "active_memory_graph_maintenance",
            "Graph memory maintenance",
            6_553_601,
        ),
        ("active_memory_repository", "Repository memory", 6_553_604),
    ] {
        let mut invocation = worker(id, id);
        invocation.node.reference.node = NodeName::new(node).assert_value();
        invocation.auxiliary = true;
        assert_eq!(
            captured_names("named", invocation, None).await,
            expected(&format!("Zeroshot · 8f21a4bc · {label}"))
        );
    }
}

#[tokio::test]
async fn parallel_repository_maintenance_batches_remain_distinct() {
    for id in [6_553_610, 6_553_614] {
        let mut invocation = worker(id, id);
        invocation.auxiliary = true;
        invocation.node.reference.node =
            NodeName::new("active_memory_repository_maintenance").assert_value();
        assert_eq!(
            captured_names("named", invocation, None).await,
            expected(&format!(
                "Zeroshot · 8f21a4bc · Repository memory maintenance · {id}"
            ))
        );
    }
}

#[tokio::test]
async fn authored_roles_keep_their_instance_even_when_named_like_a_helper() {
    for (node, label) in [
        ("active_memory_graph", "Active memory graph"),
        ("security-reviewer", "Security reviewer"),
        ("API_reviewer", "API reviewer"),
        ("_review__queue", "Review queue"),
    ] {
        let mut invocation = worker(2, 1);
        invocation.node.reference.node = NodeName::new(node).assert_value();
        assert_eq!(
            captured_names("named", invocation, None).await,
            expected(&format!("Zeroshot · 8f21a4bc · {label} · 2.1"))
        );
    }
}

#[tokio::test]
async fn resumed_threads_keep_their_existing_name() {
    assert_eq!(
        captured_names("named", worker(2, 2), Some("settled-thread")).await,
        json!([])
    );
}

#[tokio::test]
async fn naming_errors_and_missing_replies_do_not_affect_the_turn() {
    for mode in ["unsupported", "late-error", "silent"] {
        assert_eq!(
            captured_names(mode, worker(2, 1), None).await,
            expected("Zeroshot · 8f21a4bc · Worker · 2.1"),
            "{mode}"
        );
    }
}

#[tokio::test]
async fn names_never_echo_arbitrary_run_ids_secrets_or_oversize_labels() {
    let mut invocation = worker(3, 4);
    invocation.node.reference.public_run_id = None;
    invocation.node.reference.run_id = RunId::new("/private/fixture\ncredential-value");
    for node in [
        SECRET,
        "hidden_key",
        "___",
        &"a".repeat(33),
        &"a".repeat(128),
    ] {
        invocation.node.reference.node = NodeName::new(node).assert_value();
        assert_eq!(
            captured_names("named", invocation.clone(), None).await,
            expected("Zeroshot · d6e296fd · Node · 3.4")
        );
    }
    let longest = "A".repeat(32);
    invocation.node.reference.node = NodeName::new(&longest).assert_value();
    assert_eq!(
        captured_names("named", invocation, None).await,
        expected(&format!("Zeroshot · d6e296fd · {longest} · 3.4"))
    );
}
