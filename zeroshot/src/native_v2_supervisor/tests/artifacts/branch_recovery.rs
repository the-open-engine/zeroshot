use super::*;
use crate::native_v2_hosting::{ProductionHostingConfig, ProductionTargetControllerFactory};
use openengine_cluster_protocol::{InboxShowParams, RequestState, RunSuspension};

#[derive(Clone, Copy, Eq, PartialEq)]
enum CrashCut {
    PublishingFirstRequest,
    PublishingLastRequest,
    BothRequestsParked,
}

async fn parallel_harness(cut: CrashCut) -> Harness {
    let mut sibling = selected_ask();
    sibling["name"] = json!("sibling");
    sibling["artifacts"] = json!({});
    let branches = if cut == CrashCut::PublishingFirstRequest {
        vec![selected_ask(), sibling]
    } else {
        vec![sibling, selected_ask()]
    };
    let group = json!({"kind":"par","name":"reviews","state":selected_state(),"branches":branches,
        "join":{"kind":"all"},"promotedStatePaths":[]});
    let mut harness = harness(
        graph(
            sequence(vec![group, succeed("done")], selected_state()),
            selected_state(),
        ),
        json!({"text":"Review", "selected":selected_values()}),
        FakeDriver::default(),
    )
    .await;
    let (supervisor, _) =
        super::super::checkpoint_tests::RecordingCheckpointStore::attach(&harness);
    harness.supervisor = supervisor;
    harness
}

fn assert_cut(snapshot: &RunSnapshot, cut: CrashCut, id: &openengine_cluster_protocol::VectorId) {
    assert_eq!(snapshot.phase, RunPhase::Running);
    assert!(snapshot.suspension.is_none());
    let parked: BTreeSet<_> = crate::v2_run_ledger::inbox::branch_holds(snapshot)
        .map(|hold| hold.node().as_str())
        .collect();
    let expected = match cut {
        CrashCut::PublishingFirstRequest => BTreeSet::new(),
        CrashCut::PublishingLastRequest => BTreeSet::from(["sibling"]),
        CrashCut::BothRequestsParked => BTreeSet::from(["approval", "sibling"]),
    };
    assert_eq!(parked, expected);
    let pending = snapshot.pending_request.as_ref().map(|pending| {
        let RunSuspension::Request { request, .. } = &pending.suspension else {
            panic!()
        };
        &request.id
    });
    assert_eq!(pending, (cut != CrashCut::BothRequestsParked).then_some(id));
}

async fn assert_restored_workspace(directory: std::path::PathBuf, workspace: &std::path::Path) {
    use crate::native_v2_supervisor::checkpoints::{
        CheckpointRestore, CheckpointRestoreSelection, restore,
    };
    std::fs::create_dir(workspace).unwrap();
    restore(
        &CheckpointRestore {
            restore_workspace: true,
            directory,
            selection: CheckpointRestoreSelection::Latest,
        },
        workspace,
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read(workspace.join("work-in-progress")).unwrap(),
        b"retained"
    );
    assert!(!workspace.join("report").exists());
}

async fn restart_parallel_requests(cut: CrashCut) {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let mut harness = parallel_harness(cut).await;
    let CommittedPublication {
        store,
        stored,
        files,
        ..
    } = interrupt_after_publication(&mut harness, temp.path()).await;
    let pending = stored.snapshot.pending_request.clone().unwrap();
    assert!(pending.branch.is_some());
    let RunSuspension::Request { request, .. } = &pending.suspension else {
        panic!("expected a request")
    };
    let id = request.id.clone();
    assert_eq!(
        serde_json::to_value(&request.values).unwrap(),
        json!({"selected":selected_values()})
    );
    assert_eq!(files.len(), 1);
    if cut == CrashCut::BothRequestsParked {
        harness
            .supervisor
            .publish_pending_request(pending)
            .await
            .unwrap();
    }
    let stored = stored_run(&harness.ledger).await;
    assert_cut(&stored.snapshot, cut, &id);
    let root = temp.path().join("production");
    let ledger = copy_run_at_cut(&root, &harness, &stored).await;
    // The worker removed the source after publication. Recovery may snapshot the
    // retained workspace, but cannot recreate the artifact from it.
    let (workspace, checkpoints) =
        crate::native_v2_hosting::test_workspace_paths(&root, &stored.snapshot.run_id);
    std::fs::create_dir_all(workspace.parent().unwrap()).unwrap();
    std::fs::rename(temp.path().join("workspace"), &workspace).unwrap();
    std::fs::remove_dir_all(workspace.join("report")).unwrap();
    std::fs::write(workspace.join("work-in-progress"), b"retained").unwrap();
    let config = ProductionHostingConfig {
        storage_root: root,
        file_store: Some((store, identity())),
        ..ProductionHostingConfig::default()
    };
    let mut cursor = None;
    for _ in 0..2 {
        let controller = ProductionTargetControllerFactory::new(config.clone())
            .create_controller()
            .await
            .unwrap();
        let recovered = ledger
            .get(&harness.supervisor.run_id)
            .await
            .unwrap()
            .unwrap()
            .snapshot;
        let detail = controller
            .inbox_show(InboxShowParams {
                request_id: Some(id.clone()),
                ..InboxShowParams::new(recovered.run_id.clone())
            })
            .await
            .unwrap();
        assert_eq!(detail.request.id, id);
        assert_eq!(detail.request.artifacts, files);
        assert_eq!(
            serde_json::to_value(&detail.request.values).unwrap(),
            json!({"selected":selected_values()})
        );
        if cut == CrashCut::PublishingFirstRequest {
            assert_runtime_lost(&recovered);
            assert_eq!(detail.state, RequestState::Stopped);
            assert!(
                !recovered
                    .executions
                    .values()
                    .any(|node| node.reference.node.as_str() == "sibling")
            );
        } else {
            assert_eq!(recovered.phase, RunPhase::Suspended);
            assert_eq!(
                crate::v2_run_ledger::inbox::branch_holds(&recovered).count(),
                2
            );
            assert_eq!(detail.state, RequestState::Pending);
            assert!(recovered.pending_request.is_none());
        }
        if let Some(previous) = cursor.replace(recovered.cursor.clone()) {
            assert_eq!(previous, recovered.cursor);
        }
    }
    if cut != CrashCut::PublishingFirstRequest {
        assert_restored_workspace(checkpoints, &temp.path().join("restored")).await;
    }
}

#[tokio::test]
async fn restart_recovers_a_committed_request_with_a_parked_sibling() {
    restart_parallel_requests(CrashCut::PublishingLastRequest).await;
}

#[tokio::test]
async fn restart_recovers_all_parked_branches_before_run_suspension() {
    restart_parallel_requests(CrashCut::BothRequestsParked).await;
}

#[tokio::test]
async fn restart_preserves_the_receipt_without_dispatching_a_runnable_sibling() {
    restart_parallel_requests(CrashCut::PublishingFirstRequest).await;
}
