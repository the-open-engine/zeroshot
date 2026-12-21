use openengine_cluster_protocol::{RunSizeDescriptor, TargetRunSizesDiscovery};
use openengine_cluster_testkit::assertions::AssertError;

use super::*;

fn catalog(id: &str) -> TargetRunSizesDiscovery {
    let size = RunSize::new(id).assert_value();
    TargetRunSizesDiscovery::new(
        Some(size.clone()),
        vec![RunSizeDescriptor::new(size, "Target-owned resources").assert_value()],
    )
    .assert_value()
}

#[tokio::test]
async fn effective_size_is_pinned_and_original_request_replays_after_catalog_removal() {
    for (runtime, environment, expected) in [
        (None, None, "standard"),
        (None, Some("build"), "build"),
        (Some("standard"), Some("build"), "standard"),
    ] {
        let harness = harness(Behavior::Hang).await;
        let mut sizes = catalog("standard");
        sizes.sizes.extend(catalog("build").sizes);
        let controller = harness.controller.with_run_sizes(sizes);
        let mut request = request(Value::Null);
        request.submission.runtime.size = runtime.map(|id| RunSize::new(id).assert_value());
        request.submission.environment =
            environment.map(|id| serde_json::from_value(json!({"size":id})).assert_value());
        let original = request.clone();
        let first = submit_test_request(&controller, request)
            .await
            .assert_value();
        harness.driver.wait_started().await;
        let stored = harness
            .ledger
            .get(&first.run_id)
            .await
            .assert_value()
            .assert_value();
        assert_eq!(stored.snapshot.size.as_str(), expected);
        assert_eq!(stored.admitted.runtime.size(), Some(&stored.snapshot.size));
        let controller = controller
            .with_run_sizes(TargetRunSizesDiscovery::new(None, Vec::new()).assert_value());
        let replay = submit_test_request(&controller, original)
            .await
            .assert_value();
        assert!(replay.deduped);
        assert_eq!(replay.run_id, first.run_id);
        assert_eq!(harness.allocator.allocation_count(), 1);
        controller
            .force(RunForceParams::new(first.run_id))
            .await
            .assert_value();
    }
}

#[tokio::test]
async fn private_admission_requires_a_pinned_runtime_even_with_an_environment_size() {
    let mut submission = request(Value::Null).submission;
    submission.runtime.size = None;
    submission.environment = Some(serde_json::from_value(json!({"size":"build"})).assert_value());
    let error = NativeV2Admission.admit(submission).await.assert_error();
    assert!(
        error
            .to_string()
            .contains("must resolve a concrete run size")
    );
}

#[tokio::test]
async fn unoffered_size_is_rejected_before_ledger_or_capsule_allocation() {
    let harness = harness(Behavior::Complete).await;
    let controller = harness.controller.with_run_sizes(catalog("custom-big-box"));
    let mut request = request(Value::Null);
    request.submission.runtime.size = Some(RunSize::new("not-offered").assert_value());
    let error = submit_test_request(&controller, request)
        .await
        .assert_error();
    assert!(
        error
            .to_string()
            .contains("does not offer run size not-offered")
    );
    assert!(harness.ledger.list().await.assert_value().is_empty());
    assert_eq!(harness.allocator.allocation_count(), 0);
}

#[tokio::test]
async fn oversized_submissions_preserve_the_ledger_refusal_before_allocation() {
    for size in [3_000_000, 9_700_000] {
        let harness = harness(Behavior::Complete).await;
        let mut request = request(Value::Null);
        request.submission.initial_input["repository"] = json!("x".repeat(size));
        let input_bytes = serde_json::to_vec(&request.submission.initial_input)
            .assert_value()
            .len();
        let mut admitted = NativeV2Admission
            .admit(request.submission.clone())
            .await
            .assert_value();
        admitted.public_run_id = Some(request.run_id.clone());
        let submission_bytes = serde_json::to_vec(&admitted).assert_value().len();
        let error = submit_test_request(&harness.controller, request)
            .await
            .expect_err("oversized submission");
        let message = error.to_string();
        for detail in [
            submission_bytes.to_string(),
            input_bytes.to_string(),
            "2097152".into(),
            "2 MiB".into(),
        ] {
            assert!(message.contains(&detail), "missing {detail}: {message}");
        }
        assert!(harness.ledger.list().await.assert_value().is_empty());
        assert_eq!(harness.allocator.allocation_count(), 0);
        assert_eq!(harness.driver.starts.load(Ordering::SeqCst), 0);
    }
}
