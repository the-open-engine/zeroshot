use super::*;
use crate::native_v2_admission::tests::delivery_metadata::*;
use crate::native_v2_observability::NativeV2Observability;
use crate::v2_run_ledger::RunEvent;
use openengine_cluster_protocol::{RunLogsParams, RunStatus, RunStatusParams};

struct MetadataLane {
    delivery: Arc<NativeV2DeliveryAdapter>,
    metadata: Value,
    reviews: AtomicUsize,
}

#[async_trait]
impl SessionFactory for MetadataLane {
    async fn open(
        &self,
        invocation: &NodeInvocation,
        environment: &ResolvedEnvironment,
    ) -> Result<Arc<dyn NodeSession>, NodeRunnerError> {
        if matches!(invocation.binding, NodeRuntimeBinding::GitDelivery { .. }) {
            self.delivery.open(invocation, environment).await
        } else {
            Ok(Arc::new(routing::RepairSession))
        }
    }
}

#[async_trait]
impl NodeDriver for MetadataLane {
    async fn run(
        &self,
        invocation: DriverInvocation,
        control: DriverControl,
    ) -> Result<WorkerOutcome, NodeRunnerError> {
        match invocation.node.reference.node.as_str() {
            "work" => Ok(WorkerOutcome::Verified {
                output: self.metadata.clone(),
                artifacts: Vec::new(),
            }),
            "review" => {
                self.reviews.fetch_add(1, Ordering::SeqCst);
                Ok(WorkerOutcome::Verifier {
                    output: Value::Null,
                    signals: BTreeMap::from([(
                        FieldName::new("verdict").assert_value(),
                        EnumLabel::new("accepted").assert_value(),
                    )]),
                    diagnostic: Value::Null,
                    artifacts: Vec::new(),
                })
            }
            "deliver" => {
                assert_eq!(self.reviews.load(Ordering::SeqCst), 1);
                self.delivery.run(invocation, control).await
            }
            _ => Err(NodeRunnerError::InvalidRole),
        }
    }
}

#[tokio::test]
async fn generated_delivery_metadata_diagnostics_survive_review_and_observation() {
    for mode in [DeliveryMode::PullRequestV2, DeliveryMode::MergeV3] {
        for (label, patch) in invalid_metadata()
            .into_iter()
            .filter(|(label, _)| !expected_diagnostic(label).is_empty())
            .chain([("valid empty responses", json!({}))])
        {
            let repo = TempRepo::delivery();
            let mut metadata = manifest();
            metadata["title"] = json!("fix: UNTRUSTED_TITLE test-token");
            metadata["description"] = json!("UNTRUSTED_DESCRIPTION test-token");
            metadata
                .as_object_mut()
                .assert_value()
                .extend(patch.as_object().assert_value().clone());
            for response in metadata["reviewResponses"].as_array_mut().assert_value() {
                response["threadId"] = json!("UNTRUSTED_THREAD test-token");
                response["response"] = json!("UNTRUSTED_REPLY test-token");
            }
            let valid = label == "valid empty responses";
            let mut request = delivery_submission(&repo, mode, PullRequestFeedback::Consider);
            let mut graph = serde_json::to_value(metadata_graph(mode)).assert_value();
            let schema = graph["initialInput"].clone();
            graph["initialInput"] = json!({"kind":"record","fields":{}});
            request.initial_input = json!({});
            let writer = &mut graph["root"]["children"][0];
            writer["output"] = schema;
            writer["writeBindings"] = json!(
                ["title","description","issueNumber","reviewResponses"].map(|field|
                    json!({"target":[field],"value":{"node":"work","channel":"out","path":[field]}})));
            // Git and the supervisor need more than the admission fixture's one-second limit.
            graph["root"]["children"][2]["timeoutMs"] = json!(15_000);
            request.graph = serde_json::from_value(graph).assert_value();
            let deliver = NodeName::new("deliver").assert_value();
            let binding = request.runtime.nodes()[&deliver].clone();
            *request.runtime.nodes_mut() = metadata_nodes();
            request.runtime.nodes_mut().insert(deliver, binding);
            request.runtime.workspace_checkpoints = false;
            let admitted = NativeV2Admission
                .admit(request)
                .await
                .unwrap_or_else(|error| panic!("{label}: {error:?}"));
            let authority = Arc::new(FakeGitHub::new(repo.remote.clone(), Script::NoCi));
            let delivery = retained_adapter(
                &repo,
                authority.clone(),
                DeliveryPollPolicy::new(3, Duration::ZERO).assert_value(),
                DeliveryLineage::original("metadata-diagnostics"),
            );
            let lane = Arc::new(MetadataLane {
                delivery,
                metadata,
                reviews: AtomicUsize::new(0),
            });
            let runner = Arc::new(
                NativeNodeRunner::new(&admitted, lane.clone(), lane.clone()).assert_value(),
            );
            let (run_id, ledger, environments) = routing::create_delivery_run(admitted).await;
            let terminal = tokio::time::timeout(
                Duration::from_secs(20),
                NativeV2Supervisor::new(run_id.clone(), ledger.clone(), runner, environments)
                    .drive(),
            )
            .await
            .assert_value()
            .assert_value();
            assert_eq!(lane.reviews.load(Ordering::SeqCst), 1, "{label}");
            if valid {
                assert!(
                    matches!(terminal, TerminalResult::Succeeded { .. }),
                    "{terminal:?}"
                );
                assert_eq!(authority.review_requests().len(), 1);
                assert_eq!(
                    authority.review_requests()[0].source_issue,
                    Some(SourceDeliveryIssue { number: 208 })
                );
                continue;
            }
            let TerminalResult::Failed {
                context: Some(context),
                ..
            } = &terminal
            else {
                panic!("{label}: {terminal:?}")
            };
            let stored = ledger.get(&run_id).await.assert_value().assert_value();
            assert_eq!(stored.snapshot.terminal.as_ref(), Some(&terminal));
            let deliver = stored
                .snapshot
                .executions
                .values()
                .find(|e| e.reference.node.as_str() == "deliver")
                .assert_value();
            assert_eq!(deliver.outcome(), Some(&WorkerOutcome::malformed()));
            let tail = ledger.snapshot_and_tail(&run_id, None).await.assert_value();
            let failures = tail
                .events
                .iter()
                .filter_map(|entry| match &entry.event {
                    RunEvent::SafeLog {
                        diagnostic: Some(FailureDiagnosticKind::Failure),
                        line,
                        ..
                    } => Some(line.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(failures.len(), 1);
            // The same observer projects local recorded inspection and hosted status/log streams.
            let observer = NativeV2Observability::new(ledger);
            let status = observer
                .status(RunStatusParams::new(run_id.clone()))
                .await
                .assert_value();
            assert!(
                matches!(&status.status, RunStatus::Finished { terminal_result, .. } if terminal_result == &terminal)
            );
            let (_, mut logs) = observer
                .logs(RunLogsParams {
                    no_follow: false,
                    tail: None,
                    through_cursor: None,
                    run_id,
                    part_id: None,
                    from_cursor: None,
                    execution: None,
                })
                .await
                .assert_value();
            let mut observed = Vec::new();
            while let Some(event) = logs.recv().await.assert_value() {
                observed.push(event.record.message.as_str().to_owned());
            }
            for expected in expected_diagnostic(label) {
                assert!(
                    context
                        .recorded
                        .iter()
                        .any(|d| d.message.as_str().contains(expected)),
                    "{label}: {context:?}"
                );
                assert!(failures[0].contains(expected), "{label}: {failures:?}");
                assert!(
                    observed.iter().any(|line| line.contains(expected)),
                    "{label}: {observed:?}"
                );
            }
            let diagnostic = format!("{terminal:?}\n{failures:?}\n{status:?}\n{observed:?}");
            for rejected in [
                "test-token",
                "UNTRUSTED_",
                "repair-2",
                "zzzzzzzz",
                "<!-- zeroshot-delivery",
            ] {
                assert!(!diagnostic.contains(rejected), "{label}: {diagnostic}");
            }
            assert!(!authority.pushed.load(Ordering::SeqCst));
            assert!(authority.review_requests().is_empty());
            assert_eq!(authority.delivery_reads.load(Ordering::SeqCst), 0);
            assert_eq!(authority.feedback_reads.load(Ordering::SeqCst), 0);
            assert_eq!(authority.merge_requests.load(Ordering::SeqCst), 0);
            assert_eq!(
                git_output(&repo.workspace, &["rev-parse", "HEAD"]),
                repo.base
            );
            assert_eq!(git_output(&repo.remote, &["rev-parse", "main"]), repo.base);
        }
    }
}
