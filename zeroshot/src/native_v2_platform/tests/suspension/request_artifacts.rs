use super::*;
use crate::native_v2_files::{
    DiskFileStore, FileAccess, FileRetention, TargetFileHost, publication::ManagedFilePublisher,
};
use openengine_cluster_protocol::{
    FilePath, FileScope, FileSelection, InboxListParams, InboxShowParams, PublishedFile, VectorId,
};

async fn selected_file(
    controller: &NativeV2PlatformController,
    root: &RunId,
    part: &RunId,
    id: &VectorId,
) -> FileSelection {
    let mut shown = ClusterBackend::inbox_show(
        controller,
        &ConnectionContext::default(),
        InboxShowParams {
            run_id: root.clone(),
            part_id: None,
            request_id: Some(id.clone()),
        },
    )
    .await
    .unwrap();
    assert_eq!(&shown.run_id, root);
    assert!(
        !serde_json::to_string(&shown)
            .unwrap()
            .contains(part.as_str())
            || root == part
    );
    assert_eq!(&shown.request.id, id);
    assert_eq!(
        shown.state,
        openengine_cluster_protocol::RequestState::Pending
    );
    let PublishedFile::Managed { address, .. } = shown
        .request
        .artifacts
        .remove(&openengine_cluster_protocol::FieldName::new("evidence").unwrap())
        .unwrap()
    else {
        panic!("expected a managed attachment");
    };
    FileSelection {
        address,
        member: FilePath::new("").unwrap(),
    }
}

async fn assert_history_redacted(
    controller: &NativeV2PlatformController,
    part: &RunId,
    kind: &str,
) {
    let page = controller
        .observability
        .history()
        .page(part, None)
        .await
        .unwrap();
    assert!(page.complete);
    let rows: Vec<_> = page
        .events
        .iter()
        .map(|row| &row["event"])
        .filter(|event| event["kind"] == kind)
        .collect();
    assert_eq!(rows.len(), 2, "{kind}");
    let mut ids = BTreeSet::new();
    for event in rows {
        let id;
        if kind == "branch_parked" {
            id = &event["execution"];
            assert_eq!(
                event,
                &json!({"kind":"branch_parked","execution":event["execution"],"node":"wait"})
            );
        } else {
            let prior = &event["execution"];
            assert_eq!(prior["occurrence"]["node"], "wait");
            assert!(prior.get("branch").is_none(), "{event}");
            id = &prior["execution"];
        }
        assert!(ids.insert(id.as_str().unwrap().to_owned()));
    }
    assert!(
        !serde_json::to_string(&page.events)
            .unwrap()
            .contains("requests/")
    );
}

async fn cleanup(
    controller: &NativeV2PlatformController,
    files: &DiskFileStore,
    access: &FileAccess<'_>,
) -> usize {
    let now = UnixTimestampMillis::new(1).unwrap();
    let candidates = files.select_publications(access, now, true).unwrap();
    let protected = controller.protected_file_runs().await.unwrap();
    files
        .cleanup_publications(
            access,
            &FileRetention {
                candidates: &candidates,
                now,
                all: true,
                protected: &protected,
            },
        )
        .unwrap()
}

#[tokio::test]
async fn inherited_question_protects_its_producer_and_redacts_ordinary_history() {
    let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let source = temp.path().join("evidence.txt");
    std::fs::write(&source, b"original branch evidence\n").unwrap();
    let mut expected = Vec::new();
    crate::native_v2_files::pack(&source, &mut expected).unwrap();
    let (files, identity, _) =
        crate::native_v2_cli::files::local_file_store_at(temp.path()).unwrap();
    let files = Arc::new(files);
    let access = FileAccess {
        target: "local",
        identity: &identity,
    };
    let (ledger, _, runtime) = runtime_parts(Arc::new(FakeDriver::new(Behavior::Complete)));
    let gate = watch::channel(false).0;
    let allocator = SuspensionAllocator {
        preparation_gate: Some(gate.clone()),
        store: Arc::new(SuspensionStore {
            retained_ledger: true,
            file_publisher: Some(Arc::new(ManagedFilePublisher {
                workspace: temp.path().into(),
                store: files.clone(),
                identity: identity.clone(),
            })),
            ..Default::default()
        }),
        ..SuspensionAllocator::new(runtime)
    };
    let controller = NativeV2PlatformController::new_with_delivery_policy(
        ledger,
        Arc::new(allocator),
        DeliveryPolicy::Optional,
    )
    .await
    .unwrap();
    let mut submission = branches::mapped_request();
    submission.run_id = RunId::new(uuid::Uuid::now_v7().to_string());
    let mut graph = serde_json::to_value(&submission.submission.graph).unwrap();
    graph
        .pointer_mut("/root/children/0/branches/0/body/children/0")
        .unwrap()["artifacts"] = json!({"evidence":{"kind":"literal","path":"evidence.txt"}});
    submission.submission.graph = serde_json::from_value(graph).unwrap();
    let producer = submit_test_request(&controller, submission)
        .await
        .unwrap()
        .run_id;
    requests::suspended(&controller, &producer).await;
    let entries = controller
        .inbox_list(InboxListParams {
            ..Default::default()
        })
        .await
        .unwrap()
        .requests;
    let [first, second] = entries.as_slice() else {
        panic!("expected two mapped requests");
    };
    let second = &second.request_id;
    let original = selected_file(&controller, &producer, &producer, second).await;
    assert_eq!(
        original.address.scope,
        FileScope::Run {
            run_id: producer.clone()
        }
    );
    assert_history_redacted(&controller, &producer, "branch_parked").await;
    std::fs::remove_file(source).unwrap();

    let mut answer = branches::answer(&producer, first.request_id.clone());
    answer.successor_run_id = RunId::new(uuid::Uuid::now_v7().to_string());
    let child = controller.resume(answer).await.unwrap().current_part_id;
    assert_eq!(
        selected_file(&controller, &producer, &child, second).await,
        original
    );
    assert_eq!(cleanup(&controller, &files, &access).await, 0);
    gate.send_replace(true);
    requests::suspended(&controller, &child).await;
    assert_history_redacted(&controller, &child, "prior_execution").await;
    assert_eq!(cleanup(&controller, &files, &access).await, 0);
    let mut bytes = Vec::new();
    files.download(&access, &original, &mut bytes).unwrap();
    assert_eq!(bytes, expected);

    let terminal_part = controller
        .resume(branches::answer(&child, second.clone()))
        .await
        .unwrap()
        .current_part_id;
    assert!(matches!(
        terminal(&controller, &terminal_part).await,
        TerminalResult::Succeeded { .. }
    ));
    assert_eq!(cleanup(&controller, &files, &access).await, 2);
    assert!(files.download(&access, &original, &mut Vec::new()).is_err());
}
