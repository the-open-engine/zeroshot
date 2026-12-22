use super::*;

async fn script_fixture() -> Fixture {
    fixture_with_options(
        Default::default(),
        Vec::new(),
        true,
        FixtureOptions {
            max_concurrency: 8,
            public_root: None,
            script_worker: true,
        },
    )
    .await
}

#[tokio::test]
async fn explicit_postmortem_publishes_from_script_completion_without_tool_receipts() {
    let fixture = script_fixture().await;
    // Even a matching execution ID cannot grant a script native agent tool receipts.
    fixture.substantial_exploration();
    fixture.output("repository", json!("cite-script-completion"));
    fixture.output("graph", json!("cite-script-completion"));
    fixture.drive().await;
    assert_eq!(fixture.lessons().await.len(), 2);
    assert_eq!(
        fixture.driver.closed.load(Ordering::SeqCst),
        fixture.driver.opened.lock().assert_value().len()
    );
}

#[tokio::test]
async fn script_evidence_omits_private_run_payloads_in_retained_and_inline_contexts() {
    let fixture = fixture_with_options(
        Default::default(),
        vec![seed_lesson()],
        true,
        FixtureOptions {
            max_concurrency: 8,
            public_root: Some(RunId::new("public-run")),
            script_worker: true,
        },
    )
    .await;
    fixture.drive().await;
    let mut request = fixture.postmortem_request().await;
    request.admitted.initial_input = json!("private-initial");
    request.admitted.original_input = Some(json!("private-original"));
    request.primary_terminal = TerminalResult::Succeeded {
        output: json!("private-output"),
    };
    let evidence = evidence::collect(&request, Vec::new()).await.assert_value();
    let workspace = fixture._directory.path().join("workspace");
    let retained =
        definition::DefinitionFile::retained(&evidence.document, &workspace).assert_value();
    let text = std::fs::read_to_string(retained.path()).assert_value();
    assert!(!text.contains("private-"));
    let snapshot = fixture
        .store
        .lock()
        .await
        .snapshot(&fixture.query)
        .assert_value();
    let context = proposals::ProposalContext::new(
        fixture.lesson_context(&snapshot, &workspace),
        &request,
        &evidence,
        fixture.source.manifest(),
    )
    .with_retained_evidence(Some(retained.path()));
    for role in [plan::Role::RepositoryMaintenance, plan::Role::Graph] {
        let input = context.inputs(role).assert_value().remove(0);
        assert_eq!(input["evidence"]["run_id"], "public-run");
        assert_eq!(
            input["evidence"]["primary_terminal"],
            json!({"status":"succeeded"})
        );
        assert!(input["evidence"].get("initial_input").is_none());
        assert!(!input.to_string().contains("private-"));
    }
}

#[tokio::test]
async fn agentless_hosted_and_local_preparation_require_an_active_explicit_runtime() {
    use crate::active_memory::runtime::{MemoryPreparation, PreparedActiveMemory};
    let fixture = script_fixture().await;
    let workspace = fixture._directory.path().join("workspace");
    let storage = fixture._directory.path().join("local/lessons.sqlite");
    let backend = SqliteMemoryBackend::shared(fixture.store.clone());
    for (explicit, enabled) in [(false, true), (true, false), (true, true)] {
        let mut admitted = fixture.admitted.clone();
        let config = &mut admitted.runtime.global_agents_mut().postmortem;
        config.enabled = enabled;
        if !explicit {
            config.runtime = None;
        }
        let request = || MemoryPreparation {
            admitted: &admitted,
            workspace: &workspace,
            storage: Some(&storage),
        };
        let local = PreparedActiveMemory::prepare(request()).assert_value();
        let hosted =
            PreparedActiveMemory::prepare_hosted(request(), Some(backend.clone()), &fixture.run_id)
                .await
                .assert_value();
        assert_eq!(local.is_some(), explicit && enabled);
        assert_eq!(hosted.is_some(), explicit && enabled);
        assert_eq!(storage.exists(), explicit && enabled);
    }
}

#[tokio::test]
async fn discovery_citations_distinguish_recognized_context_from_own_node_evidence() {
    use crate::full_v1_reducer::StructuralOccurrence;
    use crate::native_v2_contract::{ExecutionId, ExecutionRef, NodeCompletion, NodeInstanceId};
    use openengine_cluster_protocol::{NodeName, PositiveInteger};
    let fixture = self::fixture(Default::default(), None, true).await;
    let mut graph = serde_json::to_value(&fixture.admitted.graph).assert_value();
    graph.as_object_mut().assert_value().remove("bounds");
    graph["root"]["children"]
        .as_array_mut()
        .assert_value()
        .insert(1, review_node("reviewer"));
    let mut runtime = serde_json::to_value(&fixture.admitted.runtime).assert_value();
    runtime["nodes"]["reviewer"] = runtime["nodes"]["worker"].clone();
    let submission = serde_json::from_value(json!({
        "title":"Worker review evidence","submissionKey":"worker-review-evidence","initialInput":null,
        "graph":graph,"runtime":runtime
    })).assert_value();
    let admitted = NativeV2Admission.admit(submission).await.assert_value();
    let ledger = Arc::new(FakeRunLedger::new());
    ledger
        .create_or_get(CreateRun {
            run_id: fixture.run_id.clone(),
            submission_key: IdempotencyKey::new("worker-review-evidence").assert_value(),
            submission_digest: Sha256Digest::new("0".repeat(64)).assert_value(),
            admitted: admitted.clone(),
        })
        .await
        .assert_value();
    ledger
        .append(&fixture.run_id, vec![RunEvent::RunStarted])
        .await
        .assert_value();
    let mut references = Vec::new();
    let mut logs = Vec::new();
    for (number, name, outcome) in [
        (
            1,
            "worker",
            WorkerOutcome::Verified {
                output: Value::Null,
                artifacts: Vec::new(),
            },
        ),
        (
            2,
            "reviewer",
            WorkerOutcome::Verifier {
                output: Value::Null,
                signals: BTreeMap::from([(
                    "verdict".parse().assert_value(),
                    "rejected".parse().assert_value(),
                )]),
                diagnostic: Value::Null,
                artifacts: Vec::new(),
            },
        ),
    ] {
        let name: NodeName = name.parse().assert_value();
        let reference = ExecutionRef {
            origin_run_id: None,
            public_run_id: None,
            run_id: fixture.run_id.clone(),
            node: name.clone(),
            node_instance: NodeInstanceId::new(number).assert_value(),
            execution: ExecutionId::new(number).assert_value(),
        };
        let result = ledger
            .append(
                &fixture.run_id,
                vec![
                    RunEvent::NodeStarted {
                        reference: reference.clone(),
                        occurrence: StructuralOccurrence {
                            node: name,
                            map_indices: Vec::new(),
                        },
                        attempt: PositiveInteger::new(1).assert_value(),
                        input: Value::Null,
                    },
                    RunEvent::SafeLog {
                        execution: Some(reference.execution),
                        timestamp: openengine_cluster_protocol::UnixTimestampMillis::new(1)
                            .assert_value(),
                        stream: crate::v2_run_ledger::SafeLogStream::Output,
                        line: crate::v2_run_ledger::SafeLogLine::new(
                            "Observed provider experiment",
                        )
                        .assert_value(),
                        diagnostic: None,
                    },
                    RunEvent::NodeCompleted {
                        completion: NodeCompletion { reference, outcome },
                    },
                ],
            )
            .await
            .assert_value();
        logs.push(result.events[1].cursor.as_str().to_owned());
        references.push(
            result
                .events
                .last()
                .assert_value()
                .cursor
                .as_str()
                .to_owned(),
        );
    }
    let stored = ledger
        .get(&fixture.run_id)
        .await
        .assert_value()
        .assert_value();
    let request = PostmortemRequest {
        run_id: fixture.run_id.clone(),
        environment: Arc::new(
            RunEnvironment::exact_for_admitted(&admitted, BTreeMap::new()).assert_value(),
        ),
        admitted,
        snapshot: stored.snapshot,
        primary_terminal: TerminalResult::Succeeded {
            output: Value::Null,
        },
        ledger,
    };
    let mut evidence = evidence::collect(
        &request,
        [(1, "worker"), (2, "reviewer")]
            .into_iter()
            .map(|(number, node)| ToolObservation {
                seq: number,
                node_id: node.to_owned(),
                execution_id: number,
                timestamp_ms: 1,
                tool_name: "read_file".to_owned(),
                paths: vec!["src/provider.rs".to_owned()],
            })
            .collect(),
    )
    .await
    .assert_value();
    assert!(
        references
            .iter()
            .all(|reference| evidence.references.contains(reference))
    );
    assert!(evidence.impact.episodes["worker"].allows(&references));
    let mut query = fixture.query.clone();
    query.graph_hash = Some(
        request
            .admitted
            .graph
            .identity()
            .assert_value()
            .as_str()
            .to_owned(),
    );
    let snapshot = fixture.store.lock().await.snapshot(&query).assert_value();
    let workspace = fixture._directory.path().join("workspace");
    for trimmed_index in [false, true] {
        if trimmed_index {
            // Only the displayed index is trimmed; retained records and native receipts remain.
            evidence.document["impact_episodes"] = json!({});
            evidence.document["evidence_truncated"] = json!(true);
        }
        let context = empty_proposal_context(
            proposals::LessonContext {
                snapshot: &snapshot,
                repository: &query.repository,
                graph_hash: query.graph_hash.as_deref().assert_value(),
                workspace: &workspace,
            },
            &request,
            &evidence,
        );
        for role in [plan::Role::Graph, plan::Role::Repository] {
            let input = context.inputs(role).assert_value().remove(0);
            let retained = input["evidence"]["records"].as_array().assert_value();
            for (citation, kind) in [(&references[0], "node_completed"), (&logs[0], "safe_log")] {
                let record = retained
                    .iter()
                    .find(|record| record["reference"] == *citation)
                    .assert_value();
                let event: Value =
                    serde_json::from_str(record["event"].as_str().assert_value()).assert_value();
                assert_eq!(event["kind"], kind);
            }
            for (citations, accepted) in [
                (vec![references[0].clone()], true),
                (vec!["hook:1".to_owned()], true),
                (references.clone(), true),
                (
                    vec!["hook:1".to_owned(), "hook:2".to_owned(), logs[1].clone()],
                    true,
                ),
                (vec![logs[0].clone()], false),
                (vec!["node:worker".to_owned()], false),
                (vec![logs[0].clone(), "node:worker".to_owned()], false),
                (vec![references[1].clone()], false),
                (vec!["hook:2".to_owned()], false),
            ] {
                // Recognition is necessary but does not prove ownership or evidence eligibility.
                assert!(
                    citations
                        .iter()
                        .all(|citation| evidence.references.contains(citation))
                );
                let mut proposed = candidate("worker");
                let mut citations = citations;
                citations.push("repository:src/provider.rs".to_owned());
                proposed["references"] = json!(citations);
                let admitted = context
                    .mutations(role, &input, json!({"lessons":[proposed]}))
                    .assert_value();
                if accepted {
                    assert_eq!(admitted.mutations.len(), 1);
                    assert!(admitted.rejections.is_empty());
                } else {
                    assert_only_rejection(admitted, role, proposals::ProposalRejection::Evidence);
                }
            }
            let mut proposed = candidate("worker");
            proposed["references"] = json!(["v2:999999", "repository:src/provider.rs"]);
            assert_only_rejection(
                context
                    .mutations(role, &input, json!({"lessons":[proposed]}))
                    .assert_value(),
                role,
                proposals::ProposalRejection::References,
            );
        }
        let mut proposed = candidate("worker");
        proposed["references"] = json!([references[0]]);
        assert_only_rejection(
            context
                .mutations(
                    plan::Role::Repository,
                    &json!({}),
                    json!({"lessons":[proposed]}),
                )
                .assert_value(),
            plan::Role::Repository,
            proposals::ProposalRejection::Source,
        );
    }
    let context = empty_proposal_context(
        proposals::LessonContext {
            snapshot: &snapshot,
            repository: &query.repository,
            graph_hash: query.graph_hash.as_deref().assert_value(),
            workspace: &workspace,
        },
        &request,
        &evidence,
    );
    let mut proposed = candidate("worker");
    proposed["references"] = json!(references);
    proposed["costly_recurring_reason"] =
        json!("The rejected review exposed omitted OAuth controls that recur in provider changes.");
    let admitted = context
        .mutations(plan::Role::Graph, &json!({}), json!({"lessons":[proposed]}))
        .assert_value();
    assert_eq!(admitted.mutations.len(), 1);
    assert!(admitted.rejections.is_empty());
    fixture
        .store
        .lock()
        .await
        .apply_batch(&admitted.mutations)
        .assert_value();
    let persisted = fixture
        .store
        .lock()
        .await
        .snapshot(&query)
        .assert_value()
        .lessons;
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].evidence.node_id, "worker");
    assert_eq!(persisted[0].evidence.references, references);
}

#[test]
fn discovery_prompts_explain_qualifying_citations_and_supporting_context() {
    for role in [plan::Role::Graph, plan::Role::Repository] {
        let instruction = plan::specialist_instruction(role);
        for requirement in [
            "own observed main-run completion using the exact completion position",
            "native tool receipt reference supplied in impact_episodes",
            "node_completed event",
            "log/transcript cursors and node:<node_id> references are supporting context only",
            "reviewer evidence may supplement but never replace",
            "impact_episodes is only an index",
            "if that displayed index is trimmed",
            "Distinguish map occurrences and retries",
        ] {
            assert!(instruction.contains(requirement), "{role:?}: {requirement}");
        }
    }
}

fn assert_only_rejection(
    admitted: proposals::AdmittedProposals,
    role: plan::Role,
    reason: proposals::ProposalRejection,
) {
    assert!(admitted.mutations.is_empty());
    assert_eq!(
        admitted.rejections,
        vec![format!(
            "Active Memory {} candidate 1 rejected: {reason}",
            role.name()
        )]
    );
}
