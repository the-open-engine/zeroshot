use super::*;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use crate::native_v2_candidate::test_support::NodeRequestFixture;
#[cfg(target_os = "linux")]
use crate::native_v2_cli::{BuiltinGraphTemplate, TemplateDelivery};
#[cfg(target_os = "linux")]
use crate::native_v2_comment_delivery::{
    COMMENT_DELIVERY_WORKER_REF, CommentPublicationStore, LocalCommentPublicationStore,
    PublicationStatus,
};
#[cfg(target_os = "linux")]
use crate::native_v2_supervisor::checkpoints::{
    CheckpointError, ResticCheckpointStore, ResticCheckpointStoreTestConfig,
};

#[cfg(target_os = "linux")]
#[derive(Default)]
struct ExternalStorage {
    vectors: Vec<openengine_cluster_protocol::RunVector>,
    resumed_from: Option<RunId>,
    request: Option<crate::native_v2_hosting::HostedRequestContinuation>,
    history: Vec<crate::full_v1_reducer::DurableExecution>,
    reject: bool,
    prepared: AtomicBool,
    comment_publications: Option<Arc<dyn CommentPublicationStore>>,
    checkpoint_policy: Option<bool>,
    file_inputs: Option<(RunId, Vec<PathBuf>)>,
}

#[cfg(target_os = "linux")]
#[async_trait::async_trait]
impl HostedWorkspaceStorage for ExternalStorage {
    async fn retain_delivery_state(
        &self,
        _run_id: &RunId,
        _state: &crate::native_v2_contract::DeliveryCheckpoint,
    ) -> Result<(), CheckpointError> {
        Err(std::io::Error::other("fixture has no retained recovery storage").into())
    }

    async fn prepare(
        &self,
        request: HostedWorkspaceRequest<'_>,
    ) -> Result<HostedWorkspace, CheckpointError> {
        if let Some((part, roots)) = &self.file_inputs
            && part == request.run_id
        {
            assert_eq!(request.file_inputs, roots);
        }
        if let Some(expected) = self.checkpoint_policy {
            assert_eq!(request.workspace_checkpoints, expected);
        }
        assert!(
            request.workspace.join(".git/HEAD").is_file(),
            "source must already be installed"
        );
        self.prepared.store(true, Ordering::SeqCst);
        if self.reject {
            return Err(std::io::Error::other("restore failed").into());
        }
        fs::write(
            request.workspace.join("restored.txt"),
            b"durable platform bytes",
        )?;
        self.checkpoint_authority(request)
    }

    async fn reopen(
        &self,
        request: HostedWorkspaceRequest<'_>,
    ) -> Result<HostedWorkspace, CheckpointError> {
        self.checkpoint_authority(request)
    }
}

#[cfg(target_os = "linux")]
impl ExternalStorage {
    fn checkpoint_authority(
        &self,
        request: HostedWorkspaceRequest<'_>,
    ) -> Result<HostedWorkspace, CheckpointError> {
        Ok(HostedWorkspace {
            history_through: None,
            workspace_prepared: false,
            resumed_from: self.resumed_from.clone(),
            vector_seed: self.vectors.clone(),
            comment_publications: self.comment_publications.clone(),
            checkpoints: if request.workspace_checkpoints {
                Arc::new(
                    ResticCheckpointStore::with_program(ResticCheckpointStoreTestConfig {
                        directory: request.checkpoint_directory.to_owned(),
                        repository: request.checkpoint_directory.join("repository"),
                        workspace: request.workspace.to_owned(),
                        writers: request.writers,
                        program:
                            crate::native_v2_supervisor::checkpoints::restic::ResticProgram::fake(
                                request.workspace.parent().ok_or_else(|| {
                                    std::io::Error::other("workspace has no parent")
                                })?,
                            )?,
                    })
                    .with_file_inputs(request.file_inputs.to_vec()),
                )
            } else {
                Arc::new(
                    crate::native_v2_supervisor::checkpoints::DeliveryCheckpointStore::new(
                        request.checkpoint_directory.join("receipts"),
                    ),
                )
            },
            execution_seed: self.history.clone(),
            request_continuation: self.request.clone(),
            // Recovery keeps the historical identity even after the product rename.
            delivery_run_id: Some(RunId::new("original-cloud-delivery")),
        })
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn recovering_a_parked_hosted_part_preserves_its_post_allocation_workspace() {
    use crate::v2_run_ledger::{CreateRun, RunLedger, sqlite::SqliteRunLedger};
    use openengine_cluster_protocol::{IdempotencyKey, Sha256Digest};
    let fixture =
        CheckoutFixture::with_workspace_storage("", Some(Arc::new(ExternalStorage::default())))
            .await;
    let capsule = fixture.allocate().await.assert_value();
    let file = fixture
        .allocator
        .run_path(&fixture.run_id)
        .join("workspace/restored.txt");
    fs::write(&file, b"writer output after restore").assert_value();
    let ledger = SqliteRunLedger::open(fixture.root.child("ledger.sqlite")).assert_value();
    let run = ledger
        .create_or_get(CreateRun {
            run_id: fixture.run_id.clone(),
            submission_key: IdempotencyKey::new("parked").assert_value(),
            submission_digest: Sha256Digest::new("a".repeat(64)).assert_value(),
            admitted: fixture.admitted.clone(),
        })
        .await
        .assert_value();
    fixture
        .allocator
        .recover_parked_checkpoints(run.stored())
        .await
        .assert_value()
        .assert_value();
    assert_eq!(
        fs::read(&file).assert_value(),
        b"writer output after restore"
    );
    fixture
        .allocator
        .destroy_or_confirm_absent(&fixture.run_id, RunRuntimeExit::Suspended)
        .await
        .assert_value();
    assert!(
        !file.exists(),
        "external storage now owns the completed checkpoint"
    );
    drop(capsule);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn retained_external_successor_prepares_answer_bytes_for_its_writer() {
    use crate::native_v2_files::inputs::InputAdmission;
    use openengine_cluster_protocol::{IdempotencyKey, PayloadType};

    let mut fixture = CheckoutFixture::new("").await;
    let mut files =
        crate::native_v2_cli::files::workspace_files(&fixture.root.child("library")).unwrap();
    files.directory = fixture.config.storage_root.join("workspace-inputs");
    let successor = RunId::new("retained-external-successor");
    let initial = json!(fixture.root.write("restored-input.txt", "restored\n"));
    let frozen = files
        .freeze_file_inputs(InputAdmission {
            run_id: &successor,
            owner: &successor,
            key: &IdempotencyKey::new("restored-input").unwrap(),
            schema: &PayloadType::Filepath,
            value: &initial,
            local_root: Some(fixture.root.path()),
        })
        .unwrap();
    files.materialize_file_inputs(&successor, false).unwrap();
    let config = Arc::make_mut(&mut fixture.config);
    config.workspace_storage = Some(Arc::new(ExternalStorage {
        file_inputs: Some((
            successor.clone(),
            files.file_input_roots(&successor).unwrap(),
        )),
        ..Default::default()
    }));
    config.workspace_files = Some(files.clone());
    super::file_workspaces::rebuild(&mut fixture);
    fixture.retain_untracked_workspace().await;
    let resumed = fixture
        .allocator
        .allocate_from_retained(fixture.retained_request(
            &fixture.run_id,
            &successor,
            CheckpointRestoreSelection::Continue,
        ))
        .await
        .unwrap();
    let live = json!(fixture.root.write("live-answer.txt", "live\n"));
    let accepted = fixture
        .allocator
        .accept_answer_files(InputAdmission {
            run_id: &RunId::new("parked-visit"),
            owner: &successor,
            key: &IdempotencyKey::new("live-answer").unwrap(),
            schema: &PayloadType::Filepath,
            value: &live,
            local_root: Some(fixture.root.path()),
        })
        .await
        .unwrap();
    let roots = fixture
        .allocator
        .materialize_answer_files(&successor)
        .await
        .unwrap();
    let initial = Path::new(frozen.value.as_str().unwrap());
    let answer = Path::new(accepted.value.as_str().unwrap());
    assert!(roots.iter().any(|root| answer.starts_with(root)));
    let writer = fixture
        .allocator
        .allocated_process_pool(&successor)
        .await
        .unwrap()
        .identity(crate::execution::process::HostedProcessScope::Writer)
        .unwrap();
    let mut cat = std::process::Command::new("/bin/cat");
    if unsafe { libc::geteuid() } == 0 {
        cat.uid(writer.uid()).gid(writer.gid());
    }
    let read = cat.arg(initial).arg(answer).output().unwrap();
    assert!(
        read.status.success(),
        "{}",
        String::from_utf8_lossy(&read.stderr)
    );
    assert_eq!(read.stdout, b"restored\nlive\n");
    resumed
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Completed)
        .await
        .unwrap();
    assert!(files.file_input_roots(&successor).unwrap().is_empty());
}

// Capsule allocation transfers hosted workspace ownership through the Linux boundary.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn checkpoint_opt_out_preserves_metadata_without_creating_snapshots() {
    use crate::native_v2_runner::test_support::delivery_checkpoint;
    for (external, enabled) in [(false, false), (false, true), (true, false), (true, true)] {
        let storage = external.then(|| {
            Arc::new(ExternalStorage {
                checkpoint_policy: Some(enabled),
                ..Default::default()
            }) as Arc<dyn HostedWorkspaceStorage>
        });
        let mut fixture = CheckoutFixture::with_workspace_storage("", storage).await;
        fixture.admitted.runtime.workspace_checkpoints = enabled;
        let capsule = fixture.allocate().await.assert_value();
        let store = capsule.checkpoints.as_ref().assert_value();
        let receipt = delivery_checkpoint(json!({"published":"retained"}), 1);
        store.retain_delivery_state(&receipt).await.assert_value();
        capture_checkpoint(&capsule).await;
        finish_checkpoints(&capsule).await;
        assert_eq!(store.delivery_state().await.assert_value(), Some(receipt));
        let checkpoints = fixture.checkpoints(&fixture.run_id).await;
        assert_eq!(checkpoints.checkpoints.is_empty(), !enabled);
        capsule
            .cleanup
            .destroy_or_confirm_absent(RunRuntimeExit::Failed)
            .await
            .assert_value();
    }
}

// Capsule allocation transfers hosted workspace ownership through the Linux boundary.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_point_without_a_history_boundary_is_refused_with_the_restart_it_leaves() {
    let fixture = CheckoutFixture::new("").await;
    let capsule = fixture.allocate().await.assert_value();
    // `enter` records no cursor, the shape that earlier releases saved.
    capture_checkpoint(&capsule).await;
    let listed = fixture.checkpoints(&fixture.run_id).await;
    let error = fixture
        .allocator
        .checkpoint_history_through(&fixture.run_id, &listed.checkpoints[0].checkpoint_id)
        .await
        .assert_error();
    assert!(error.lacks_history_boundary(), "{error}");
    let message = error.to_string();
    assert!(
        message.contains("earlier Zeroshot version") && message.contains("--restart"),
        "{message}"
    );
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Completed)
        .await
        .assert_value();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn external_workspace_restore_precedes_dispatch_and_preserves_delivery_lineage() {
    let fixture = CheckoutFixture::with_workspace_storage(
        "",
        Some(Arc::new(ExternalStorage {
            reject: false,
            comment_publications: None,
            ..Default::default()
        })),
    )
    .await;
    let capsule = fixture.allocate().await.assert_value();
    let workspace = fixture
        .allocator
        .run_path(&fixture.run_id)
        .join("workspace");
    assert_eq!(
        fs::read(workspace.join("restored.txt")).assert_value(),
        b"durable platform bytes"
    );
    assert!(capsule.checkpoints.is_some());
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Failed)
        .await
        .assert_value();
    assert_eq!(
        fixture.allocator.recovery_delivery_run_id(&fixture.run_id),
        Some(RunId::new("original-cloud-delivery"))
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn external_restore_failure_never_releases_an_allocated_capsule() {
    let storage = Arc::new(ExternalStorage {
        reject: true,
        ..Default::default()
    });
    let fixture = CheckoutFixture::with_workspace_storage("", Some(storage.clone())).await;
    assert!(matches!(
        fixture.allocate().await,
        Err(CapsuleAllocationUnavailable::Runtime)
    ));
    assert!(storage.prepared.load(Ordering::SeqCst));
    assert!(!fixture.allocator.run_path(&fixture.run_id).exists());
}

#[cfg(target_os = "linux")]
const COMMENT_URL: &str = "https://github.com/acme/project/pull/17";
#[cfg(target_os = "linux")]
const COMMENT_GH: &str = r#"#!/usr/bin/env python3
import json, os, pathlib, sys
assert os.environ['GH_TOKEN'] == 'checkout-secret'
assert sys.argv[1] == 'api'
fixture = pathlib.Path(sys.argv[0])
endpoint = sys.argv[2]
posted = fixture.with_suffix('.posted')
if endpoint == 'graphql':
    result = {'data': {'viewer': {'id': 'HOST_ACTOR'}}}
elif endpoint == 'repos/acme/project/issues/17':
    result = {'number': 17, 'pull_request': {}}
elif endpoint == 'repos/acme/project/pulls/17':
    result = json.loads(fixture.with_suffix('.scope').read_text())
elif endpoint == 'repos/acme/project/issues/17/comments?per_page=100&page=1':
    result = [json.loads(posted.read_text())] if posted.exists() else []
elif endpoint == 'repos/acme/project/issues/17/comments':
    assert sys.argv[3:] == ['--method', 'POST', '--input', '-', '--header', 'X-GitHub-Api-Version: 2026-03-10']
    result = {'id': 23, 'html_url': 'https://github.com/acme/project/pull/17#issuecomment-23',
              'issue_url': 'https://api.github.com/repos/acme/project/issues/17',
              'body': json.load(sys.stdin)['body'], 'user': {'node_id': 'HOST_ACTOR'}}
    posted.write_text(json.dumps(result))
    with fixture.with_suffix('.posts').open('a') as count: count.write('x')
elif endpoint == 'repos/acme/project/issues/comments/23':
    result = json.loads(posted.read_text())
else:
    raise AssertionError(endpoint)
print(json.dumps(result))
"#;

#[cfg(target_os = "linux")]
async fn comment_fixture(
    host_supplied_store: bool,
) -> (CheckoutFixture, LocalCommentPublicationStore) {
    let mut fixture = CheckoutFixture::new("").await;
    let scope = json!({
        "baseRepository":"acme/project", "baseBranch":"main",
        "baseRevision":fixture._repository.main_revision,
        "headRepository":"acme/project", "headBranch":"feature",
        "headRevision":fixture._repository.feature_revision,
    });
    let runtime = serde_json::from_value(json!({
        "harness":"codex","provider":"openai","size":"small",
        "activeMemory":{"repository":false,"graph":false},
        "globalAgents":{"postmortem":{"enabled":false}},
        "nodes":{
            "classifier":{"kind":"agent","model":"fixture-model"},
            "reproducer":{"kind":"agent","model":"fixture-model"},
            "code_checker":{"kind":"agent","model":"fixture-model"},
            "deliver":{"kind":"comment_delivery","connections":{"github":["GH_TOKEN"]}}
        }
    }))
    .assert_value();
    let mut request = submission(
        runtime,
        &fixture._repository.feature_revision,
        "hosted-comment",
    );
    crate::native_v2_candidate::test_support::git(
        &fixture._repository.remote,
        &[
            "update-ref",
            "refs/pull/17/head",
            &fixture._repository.feature_revision,
        ],
    );
    request.graph = BuiltinGraphTemplate::PrReview
        .materialize(TemplateDelivery::Comment)
        .assert_value();
    request.initial_input = json!({
        "url":COMMENT_URL,
        "context":{"title":"Scoped PR", "body":"Review this", "reviewScope":scope,
                   "linkedIssues":[]}
    });
    fixture.admitted = admit(request).await;
    let program = fixture.root.write_executable(
        "gh-fixture",
        &openengine_cluster_testkit::fixture::python3_script(COMMENT_GH),
    );
    fs::write(
        program.with_extension("scope"),
        serde_json::to_vec(&json!({
            "base":{"repo":{"full_name":"acme/project"},"ref":"main",
                    "sha":fixture._repository.main_revision},
            "head":{"repo":{"full_name":"acme/project"},"ref":"feature",
                    "sha":fixture._repository.feature_revision}
        }))
        .assert_value(),
    )
    .assert_value();
    let fallback = fixture
        .root
        .child("comment-publications/original-cloud-delivery.json");
    let store = LocalCommentPublicationStore::new(if host_supplied_store {
        fixture
            .root
            .child("cloud-publications/authorized-slot.json")
    } else {
        fallback
    });
    let mut config = capsule_config(fixture.root.path().to_owned());
    config.gh_program = program;
    config.workspace_storage = Some(Arc::new(ExternalStorage {
        reject: false,
        comment_publications: host_supplied_store
            .then(|| Arc::new(store.clone()) as Arc<dyn CommentPublicationStore>),
        ..Default::default()
    }));
    fixture.allocator =
        ProductionCapsuleAllocator::new(Arc::new(config), fixture.diagnostics.clone())
            .assert_value()
            .with_test_filesystem_and_source(
                fixture._repository.remote.clone(),
                portable_filesystem,
            );
    (fixture, store)
}

#[cfg(target_os = "linux")]
async fn dispatch_comment(
    fixture: &CheckoutFixture,
    capsule: &AllocatedCapsule,
    input: Value,
    execution: u64,
) -> Result<Value, crate::native_v2_runner::NodeRunnerError> {
    let node = NodeName::new("deliver").assert_value();
    let mut request = NodeRequestFixture {
        run_id: fixture.run_id.as_str(),
        node: "deliver",
        node_instance: 1,
        execution,
        worker: COMMENT_DELIVERY_WORKER_REF,
        instructions: "Unused native-node instructions",
        input,
        binding: fixture.admitted.runtime.nodes()[&node].clone(),
        environment: BTreeMap::from([(environment_name("GH_TOKEN"), CHECKOUT_TOKEN.to_owned())]),
    }
    .into_request();
    request.invocation.instructions = None;
    let mut handle = capsule.runner.start(request).await?;
    let outcome = handle.completion().await?.outcome;
    let openengine_cluster_protocol::WorkerOutcome::Verifier { output, .. } = outcome else {
        panic!("native publisher must return a verifier receipt");
    };
    Ok(output)
}

#[cfg(target_os = "linux")]
struct QuietCommentPreparation;

#[cfg(target_os = "linux")]
#[async_trait::async_trait]
impl crate::native_v2_platform::PreparationProgress for QuietCommentPreparation {
    async fn log(&self, _line: &str) -> Result<(), CapsuleAllocationUnavailable> {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
async fn allocate_comment(fixture: &CheckoutFixture) -> AllocatedCapsule {
    let environment = RunEnvironment::from_available(
        &fixture.admitted.runtime,
        None,
        &BTreeMap::from([(environment_name("GH_TOKEN"), CHECKOUT_TOKEN.to_owned())]),
    )
    .assert_value();
    let result = fixture
        .allocator
        .allocate(crate::native_v2_platform::CapsuleAllocationRequest {
            run_id: &fixture.run_id,
            admitted: &fixture.admitted,
            github_token: Some(CHECKOUT_TOKEN),
            git_credentials: None,
            commit_identity: None,
            commit_co_author: None,
            preparation: crate::native_v2_platform::CapsulePreparation {
                environment,
                progress: Arc::new(QuietCommentPreparation),
            },
        })
        .await;
    if let Err(error) = &result {
        panic!(
            "comment allocation failed: {error:?}; {:?}",
            fixture.diagnostics.snapshot(&fixture.run_id)
        );
    }
    result.assert_value()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn hosted_comment_candidate_uses_authorized_store_scope_and_restored_delivery_lineage() {
    for host_supplied_store in [false, true] {
        let (mut fixture, store) = comment_fixture(host_supplied_store).await;
        let scope = fixture.admitted.initial_input["context"]["reviewScope"].clone();
        let input = json!({"url":COMMENT_URL,"body":"No actionable findings.","reviewScope":scope});
        let capsule = allocate_comment(&fixture).await;
        let mut changed = input.clone();
        changed["reviewScope"]["headRevision"] = json!("f".repeat(40));
        assert!(
            dispatch_comment(&fixture, &capsule, changed, 1)
                .await
                .is_err()
        );
        assert!(!fixture.root.child("gh-fixture.posted").exists());
        let first = dispatch_comment(&fixture, &capsule, input.clone(), 2)
            .await
            .assert_value();
        assert_eq!(
            first["receipt"]["sourceRevision"],
            fixture._repository.feature_revision
        );
        assert_eq!(first["receipt"]["destinationUrl"], COMMENT_URL);
        let publication = store.load().await.assert_value().assert_value();
        assert!(matches!(
            publication.status,
            PublicationStatus::Confirmed { .. }
        ));
        assert_eq!(
            fixture
                .root
                .child("comment-publications/original-cloud-delivery.json")
                .exists(),
            !host_supplied_store,
        );
        let posted: Value =
            serde_json::from_str(&fixture.root.read("gh-fixture.posted")).assert_value();
        let body = posted["body"].as_str().assert_value();
        assert!(body.contains(&fixture._repository.main_revision));
        assert!(body.contains(&fixture._repository.feature_revision));
        capsule
            .cleanup
            .destroy_or_confirm_absent(RunRuntimeExit::Completed)
            .await
            .assert_value();

        fixture.run_id = RunId::new("resumed-hosted-comment");
        let successor = allocate_comment(&fixture).await;
        let resumed = dispatch_comment(&fixture, &successor, input, 3)
            .await
            .assert_value();
        assert_eq!(resumed, first);
        assert_eq!(store.load().await.assert_value(), Some(publication));
        assert_eq!(fixture.root.read("gh-fixture.posts"), "x");
        successor
            .cleanup
            .destroy_or_confirm_absent(RunRuntimeExit::Completed)
            .await
            .assert_value();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn owned_storage_is_opt_in_and_returns_the_successors_exact_vector_record() {
    use crate::native_v2_target_authority::TargetControllerFactory;
    use openengine_cluster_protocol::{RunVectorContent, VectorId};
    let predecessor = RunId::new("host-predecessor");
    let vector = openengine_cluster_protocol::RunVector {
        id: VectorId::new("original-entry").assert_value(),
        run_id: predecessor.clone(),
        created_at: crate::native_v2_runner::current_timestamp(),
        content: RunVectorContent::SuspendRequest {},
    };
    let mut fixture = CheckoutFixture::with_workspace_storage(
        "",
        Some(Arc::new(ExternalStorage {
            vectors: vec![vector.clone()],
            resumed_from: Some(predecessor.clone()),
            ..Default::default()
        })),
    )
    .await;
    assert!(fixture.allocator.suspension_policy().is_none());
    assert!(
        !ProductionTargetControllerFactory::new(fixture.config.as_ref().clone())
            .supports_run_suspension()
    );
    let mut config = fixture.config.as_ref().clone();
    let grace = std::time::Duration::from_secs(900);
    config.suspension = Some(crate::native_v2_wait::WaitPolicy {
        in_place_threshold: Some(grace),
        ..Default::default()
    });
    assert!(config.request_grace().is_zero());
    config.request_ask = true;
    assert!(ProductionTargetControllerFactory::new(config.clone()).supports_run_suspension());
    fixture.allocator =
        ProductionCapsuleAllocator::new(Arc::new(config), fixture.diagnostics.clone())
            .assert_value()
            .with_test_filesystem_and_source(
                fixture._repository.remote.clone(),
                portable_filesystem,
            );
    assert!(fixture.allocator.suspension_policy().is_some());
    assert_eq!(fixture.allocator.request_grace(), grace);
    let capsule = fixture.allocate().await.assert_value();
    assert_eq!(capsule.vector_seed[0], vector);
    assert!(
        matches!(&capsule.vector_seed[1].content, RunVectorContent::Continuation {resumed_from, ..} if resumed_from == &predecessor)
    );
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Suspended)
        .await
        .assert_value();
    assert!(
        !fixture.allocator.run_path(&fixture.run_id).exists(),
        "owned storage disposes the allocation after publication"
    );
}

fn request_continuation(expired: bool) -> crate::native_v2_hosting::HostedRequestContinuation {
    use openengine_cluster_protocol::{RunResumeFrom, UnixTimestampMillis};
    let suspension = serde_json::from_value(json!({
        "reason": "request", "node": "approval", "createdAt": 1000,
        "request": {
            "id": "question", "text": "Approve?",
            "signals": {"decision": ["approved", "rejected"]},
            "output": {"kind": "record", "fields": {}},
            "expiresAt": if expired {1001} else {openengine_cluster_protocol::MAX_SAFE_GENERATION}
        }
    }))
    .assert_value();
    let from = if expired {
        RunResumeFrom::Expiry { request_id: None }
    } else {
        serde_json::from_value(
            json!({"kind":"answer","signals":{"decision":"approved"},"output":{}}),
        )
        .assert_value()
    };
    crate::native_v2_hosting::HostedRequestContinuation::validate(
        suspension,
        from,
        UnixTimestampMillis::new(if expired { 1001 } else { 1000 }).assert_value(),
    )
    .assert_value()
}
#[cfg(target_os = "linux")]
fn pending_request() -> crate::full_v1_reducer::DurableExecution {
    use crate::full_v1_reducer::*;
    DurableExecution {
        origin_run_id: None,
        branch: None,
        delivery_state: None,
        dispatch_position: HistoryPosition::new(1).assert_value(),
        node_instance: NodeInstanceId::new(1).assert_value(),
        execution: ExecutionId::new(1).assert_value(),
        occurrence: StructuralOccurrence {
            node: NodeName::new("approval").assert_value(),
            map_indices: vec![],
        },
        attempt: openengine_cluster_protocol::PositiveInteger::new(1).assert_value(),
        input: json!({"text":"Approve?"}),
        state: DurableExecutionState::Active,
    }
}
#[cfg(target_os = "linux")]
async fn request_workspace_fixture(enabled: bool, expired: bool) -> CheckoutFixture {
    request_workspace_with_continuation(enabled, request_continuation(expired)).await
}
#[cfg(target_os = "linux")]
async fn request_workspace_with_continuation(
    enabled: bool,
    continuation: crate::native_v2_hosting::HostedRequestContinuation,
) -> CheckoutFixture {
    let openengine_cluster_protocol::RunSuspension::Request {
        request: question, ..
    } = &continuation.suspension
    else {
        unreachable!()
    };
    let output = question.output.clone();
    let storage = ExternalStorage {
        resumed_from: Some(RunId::new("request-source")),
        request: Some(continuation),
        history: vec![pending_request()],
        ..Default::default()
    };
    let mut fixture = CheckoutFixture::with_workspace_storage("", Some(Arc::new(storage))).await;
    let mut config = (*fixture.config).clone();
    config.request_ask = enabled;
    config.suspension = Some(Default::default());
    fixture.config = Arc::new(config);
    fixture.restart_allocator();
    let runtime:RuntimePlan=serde_json::from_value(json!({"harness":"codex","provider":"openai","size":"small","activeMemory":{"repository":false,"graph":false},"nodes":{"approval":{"kind":"request"}}})).assert_value();
    let mut request = submission(runtime, &fixture._repository.main_revision, "host-request");
    request.graph = serde_json::from_value(json!({
        "profile": "openengine.graph.full/v1",
        "initialInput": {
            "kind": "record",
            "fields": {"text": {"required": true, "type": {"kind": "string"}}}
        },
        "policy": {"policy": "policy.native-v2@1", "default": "deny"},
        "root": {
            "kind": "seq",
            "name": "root",
            "state": {
                "kind": "record",
                "fields": {"text": {"required": true, "type": {"kind": "string"}}}
            },
            "children": [
                {
                    "kind": "verifier",
                    "name": "approval",
                    "worker": crate::native_v2_request::ASK_WORKER_REF,
                    "input": crate::native_v2_request::input_schema().assert_value(),
                    "output": output,
                    "signals": {"decision": ["approved", "rejected"]},
                    "diagnostic": crate::native_v2_wait::diagnostic_schema().assert_value(),
                    "inputBindings": [{
                        "target": ["text"],
                        "value": {"source": "state", "path": ["text"]}
                    }],
                    "writeBindings": [],
                    "attempts": 1
                },
                {"kind": "succeed", "name": "done", "output": {"kind": "null"}, "bindings": []}
            ],
            "promotedStatePaths": []
        }
    }))
    .assert_value();
    request.initial_input = json!({"text":"Approve?"});
    fixture.admitted = admit(request).await;
    fixture
}
#[cfg(target_os = "linux")]
#[tokio::test]
async fn external_request_history_settles_before_any_worker_and_requires_independent_opt_in() {
    use crate::full_v1_reducer::DurableExecutionState;
    use openengine_cluster_protocol::{WorkerOutcome, WorkerErrorCode};
    assert!(
        request_workspace_fixture(false, false)
            .await
            .allocate()
            .await
            .is_err()
    );
    for expired in [false, true] {
        let fixture = request_workspace_fixture(true, expired).await;
        let capsule = fixture.allocate().await.assert_value();
        let DurableExecutionState::Settled { outcome, .. } = &capsule.execution_seed[0].state
        else {
            panic!("request was not settled");
        };
        assert!(matches!(
            (outcome, expired),
            (WorkerOutcome::Verifier { .. }, false)
                | (
                    WorkerOutcome::Error {
                        code: WorkerErrorCode::Timeout,
                        ..
                    },
                    true
                )
        ));
        assert!(capsule.vector_seed.iter().any(|entry| matches!(
            (&entry.content, expired),
            (
                openengine_cluster_protocol::RunVectorContent::Answer { .. },
                false
            ) | (
                openengine_cluster_protocol::RunVectorContent::Expiry { .. },
                true
            )
        )));
        capsule
            .cleanup
            .destroy_or_confirm_absent(RunRuntimeExit::Failed)
            .await
            .assert_value();
    }
}
#[cfg(target_os = "linux")]
#[tokio::test]
async fn external_storage_restores_attested_receipt_separately_from_worker_file_value() {
    use crate::full_v1_reducer::DurableExecutionState;
    use crate::native_v2_hosting::HostedRequestContinuation;
    use openengine_cluster_protocol::{
        RequestAnswer, RunResumeFrom, RunSuspension, RunVectorContent, VerifiedAnswerActor,
        WorkerOutcome,
    };
    let mut suspension = request_continuation(false).suspension;
    let RunSuspension::Request { request, .. } = &mut suspension else {
        unreachable!()
    };
    request.output = serde_json::from_value(json!({"kind":"record","fields":{
        "document":{"type":{"kind":"filepath"},"required":true}
    }}))
    .unwrap();
    let original = RequestAnswer {
        signals: serde_json::from_value(json!({"decision":"approved"})).unwrap(),
        output: json!({"document":{"kind":"staged","runId":"upload-namespace","operation":"answer"}}),
    };
    let output = json!({"document":"/private/inputs/report.txt"});
    let actor = VerifiedAnswerActor {
        answered_by: serde_json::from_value(
            json!({"kind":"service","displayName":"Review service"}),
        )
        .unwrap(),
        subject: "verified-service".into(),
    };
    let now = crate::native_v2_runner::current_timestamp();
    let continuation = HostedRequestContinuation::validate_attested(
        suspension,
        RunResumeFrom::Answer {
            request_id: None,
            signals: original.signals.clone(),
            output: output.clone(),
        },
        (original.clone(), actor.clone()),
        now,
    )
    .unwrap();
    let fixture = request_workspace_with_continuation(true, continuation.clone()).await;
    let capsule = fixture.allocate().await.unwrap();
    assert_eq!(capsule.request_continuation.as_ref(), Some(&continuation));
    assert!(matches!(&capsule.execution_seed[0].state,
        DurableExecutionState::Settled { outcome: WorkerOutcome::Verifier { output: actual, .. }, .. } if actual == &output));
    assert!(capsule.vector_seed.iter().any(|vector| matches!(&vector.content,
        RunVectorContent::Answer { answer: Some(answer), answered_by: Some(answered_by), answered_at: Some(answered_at), .. }
            if answer == &original && answered_by == &actor.answered_by && answered_at == &now)));
    capsule
        .cleanup
        .destroy_or_confirm_absent(RunRuntimeExit::Failed)
        .await
        .unwrap();
}

#[test]
fn host_can_validate_shape_and_deadline_before_starting_anything() {
    use openengine_cluster_protocol::{RunResumeFrom, UnixTimestampMillis};
    use crate::native_v2_hosting::HostedRequestContinuation;
    let mut suspension = request_continuation(false).suspension;
    if let openengine_cluster_protocol::RunSuspension::Request { request, .. } = &mut suspension {
        request.expires_at = UnixTimestampMillis::new(2000).assert_value();
    }
    let answer: RunResumeFrom = serde_json::from_value(json!({
        "kind":"answer", "signals":{"decision":"approved"}, "output":{}
    }))
    .assert_value();
    let validate = |from, now| {
        HostedRequestContinuation::validate(
            suspension.clone(),
            from,
            UnixTimestampMillis::new(now).assert_value(),
        )
    };
    assert!(validate(answer.clone(), 1999).is_ok());
    assert!(validate(answer, 2000).unwrap_err().contains("expired"));
    assert!(validate(RunResumeFrom::Expiry { request_id: None }, 1999).is_err());
    assert!(validate(RunResumeFrom::Expiry { request_id: None }, 2000).is_ok());
    assert!(
        validate(
            RunResumeFrom::Answer {
                request_id: None,
                signals: Default::default(),
                output: json!({}),
            },
            1999
        )
        .unwrap_err()
        .contains("signals.decision")
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn accepted_host_resolution_survives_restoration_after_deadline_or_on_a_behind_clock() {
    use crate::full_v1_reducer::DurableExecutionState;
    use crate::native_v2_hosting::HostedRequestContinuation;
    use openengine_cluster_protocol::{
        RunResumeFrom, RunSuspension, UnixTimestampMillis, WorkerOutcome, WorkerErrorCode,
    };
    for expired in [false, true] {
        let mut suspension = request_continuation(false).suspension;
        let deadline = if expired {
            openengine_cluster_protocol::MAX_SAFE_GENERATION
        } else {
            1001
        };
        if let RunSuspension::Request { request, .. } = &mut suspension {
            request.expires_at = UnixTimestampMillis::new(deadline).assert_value();
        }
        let now = crate::native_v2_runner::current_timestamp().get();
        assert_eq!(
            now < deadline,
            expired,
            "fixture must straddle the allocator's clock"
        );
        let from = if expired {
            RunResumeFrom::Expiry { request_id: None }
        } else {
            serde_json::from_value(
                json!({"kind":"answer","signals":{"decision":"approved"},"output":{}}),
            )
            .assert_value()
        };
        let accepted = HostedRequestContinuation::validate(
            suspension,
            from,
            UnixTimestampMillis::new(if expired { deadline } else { 1000 }).assert_value(),
        )
        .assert_value();
        let fixture = request_workspace_with_continuation(true, accepted).await;
        let capsule = fixture.allocate().await.assert_value();
        let DurableExecutionState::Settled { outcome, .. } = &capsule.execution_seed[0].state
        else {
            panic!("host's accepted resolution was not settled");
        };
        assert!(matches!(
            (outcome, expired),
            (WorkerOutcome::Verifier { .. }, false)
                | (
                    WorkerOutcome::Error {
                        code: WorkerErrorCode::Timeout,
                        ..
                    },
                    true
                )
        ));
        capsule
            .cleanup
            .destroy_or_confirm_absent(RunRuntimeExit::Failed)
            .await
            .assert_value();
    }
}
