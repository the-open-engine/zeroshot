use openengine_cluster_protocol::{
    DeliveryChecks, DeliveryQueue, DeliveryReviewState, DeliveryStatus, HostedRunListResult,
    HostedRunStatusResult, HostedRunWatchEventNotification, RunForceResult, RunListResult,
    RunStatusResult, RunWatchEventNotification,
};
use openengine_cluster_testkit::{assertions::AssertValue, delivery_status_fixture};
use serde_json::json;

#[test]
fn provider_checks_and_queue_are_independent_for_an_observed_head() {
    for provider in [
        "source.github",
        "source.gitlab",
        "source.azure-devops",
        "source.forgejo",
    ] {
        for checks in [
            None,
            Some(DeliveryChecks::NotRequired),
            Some(DeliveryChecks::Failed),
            Some(DeliveryChecks::Pending),
            Some(DeliveryChecks::Passed),
        ] {
            let observation = DeliveryStatus {
                provider: Some(provider.into()),
                checks,
                merge_queue: None,
                url: None,
                ..*delivery_status_fixture()
            };
            let value = json!(observation);
            assert!(value.get("mergeQueue").is_none());
            assert_eq!(value.get("checks").is_some(), checks.is_some());
            assert_eq!(
                serde_json::from_value::<DeliveryStatus>(value).assert_value(),
                observation
            );
        }
    }
    let push = DeliveryStatus {
        provider: None,
        state: DeliveryReviewState::Pushed,
        pull_request_id: None,
        url: None,
        merge_queue: None,
        checks: None,
        ..*delivery_status_fixture()
    };
    assert!(push.is_valid());
    assert_eq!(
        serde_json::from_value::<DeliveryStatus>(json!(push)).assert_value(),
        push
    );
    for state in [
        DeliveryReviewState::Open,
        DeliveryReviewState::Conflict,
        DeliveryReviewState::Closed,
        DeliveryReviewState::Merged,
    ] {
        let observation = DeliveryStatus {
            state,
            merge_queue: Some(DeliveryQueue::Inactive),
            ..*delivery_status_fixture()
        };
        assert_eq!(
            serde_json::from_value::<DeliveryStatus>(json!(observation)).assert_value(),
            observation
        );
    }
}

#[test]
fn reject_unbounded_unsafe_and_inconsistent_delivery_claims() {
    for (field, invalid) in [
        ("url", json!("https://token@example.org/owner/repo/pull/42")),
        (
            "url",
            json!("https://example.org/pull/42?access_token=secret"),
        ),
        ("url", json!("https://example.org/pull/42#secret")),
        ("url", json!("http://example.org/pull/42")),
        ("url", json!("javascript:alert(1)")),
        ("repository", json!("https://example.org/remote")),
        ("repository", json!("x".repeat(256))),
        ("provider", json!("not a provider")),
        ("provider", json!(null)),
        ("pullRequestId", json!("x".repeat(257))),
        ("pullRequestId", json!(null)),
        ("pullRequestId", json!("https://untrusted.example")),
        ("pullRequestId", json!("0")),
        ("pullRequestId", json!("017")),
        ("pullRequestId", json!("+17")),
        ("headBranch", json!("../branch")),
        ("headRevision", json!("abcdef")),
        ("observedAt", json!(-1)),
        ("state", json!("pushed")),
        ("state", json!("closed")),
        ("state", json!("conflict")),
        ("state", json!("merged")),
        ("provider", json!("source.gitlab")),
        ("diagnostic", json!("secret")),
    ] {
        let mut value = json!(delivery_status_fixture());
        value[field] = invalid;
        assert!(
            serde_json::from_value::<DeliveryStatus>(value).is_err(),
            "{field}"
        );
    }
}

#[test]
fn delivery_schema_preserves_queue_and_publication_invariants() {
    let schema = json!(schemars::schema_for!(DeliveryStatus));
    let validator = jsonschema::validator_for(&schema).assert_value();
    let mut observation = json!(delivery_status_fixture());
    assert!(validator.is_valid(&observation));
    observation["state"] = json!("merged");
    assert!(!validator.is_valid(&observation));
    observation["mergeQueue"] = json!("inactive");
    assert!(validator.is_valid(&observation));
    observation["provider"] = json!("source.gitlab");
    assert!(!validator.is_valid(&observation));
    observation["mergeQueue"] = json!(null);
    assert!(validator.is_valid(&observation));
    observation["state"] = json!("pushed");
    assert!(!validator.is_valid(&observation));
}

#[test]
fn delivery_survives_public_and_hosted_status_list_force_and_watch() {
    let delivery = delivery_status_fixture();
    let mut projection = json!({
        "runId": "run-1", "title": "Review", "size": "small", "atCursor": "v2:7",
        "status": { "phase": "running", "activeExecutions": [] }
    });
    let old: RunStatusResult = serde_json::from_value(projection.clone()).assert_value();
    assert!(old.delivery_status.is_none());
    assert!(json!(old).get("deliveryStatus").is_none());
    projection["deliveryStatus"] = json!(delivery);
    let status: RunStatusResult = serde_json::from_value(projection.clone()).assert_value();
    let force: RunForceResult = serde_json::from_value(projection.clone()).assert_value();
    let hosted = HostedRunListResult::from(RunListResult { runs: vec![status] });
    assert_eq!(json!(hosted)["runs"][0], projection);
    assert_eq!(json!(HostedRunStatusResult::from(force)), projection);

    let object = projection.as_object_mut().assert_value();
    object.remove("atCursor");
    object.insert("cursor".into(), json!("v2:7"));
    object.insert("subscriptionId".into(), json!("sub-1"));
    let event: RunWatchEventNotification =
        serde_json::from_value(projection.clone()).assert_value();
    assert_eq!(
        json!(HostedRunWatchEventNotification::from(event)),
        projection
    );
}
