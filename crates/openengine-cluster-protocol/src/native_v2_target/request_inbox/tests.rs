use crate::*;
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{Value, json};

#[test]
fn private_routing_is_strict_and_omission_preserves_both_launch_shapes() {
    let inline: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/native-v2-target-request.json"
    ))
    .assert_value();
    let submission = &inline["submission"];
    let profile = json!({"runId": inline["runId"], "profile":{"scope":"user","name":"child"},
        "title":"Child", "initialInput":null, "source":submission["source"],
        "submissionKey":"retry-key", "connections":{}});
    for mut value in [inline, profile] {
        let decode = |value: Value| -> Result<Value, serde_json::Error> {
            if value.get("submission").is_some() {
                serde_json::to_value(serde_json::from_value::<TargetRunRequest>(value)?)
            } else {
                serde_json::to_value(serde_json::from_value::<RunProfileRunRequest>(value)?)
            }
        };
        assert!(
            decode(value.clone())
                .assert_value()
                .get("requests")
                .is_none()
        );
        value["requests"] = json!("invoker");
        assert_eq!(decode(value.clone()).assert_value()["requests"], "invoker");
        for invalid in [
            Value::Null,
            json!("human"),
            json!({"ownerId":"other"}),
            json!({"recipient":"invoker"}),
            json!(false),
        ] {
            value["requests"] = invalid;
            assert!(decode(value.clone()).is_err());
        }
        value.as_object_mut().assert_value().remove("requests");
        for key in ["ownerId", "recipientRunId", "access"] {
            value[key] = json!("other");
            assert!(decode(value.clone()).is_err());
            value.as_object_mut().assert_value().remove(key);
        }
    }
}

#[test]
fn malformed_optional_marker_disables_only_inbox() {
    for marker in [
        Value::Null,
        json!(true),
        json!({}),
        json!({"kind":"unknown"}),
        json!({"kind":REQUEST_INBOX_KIND,"ownerId":"other"}),
    ] {
        let extensions: TargetDiscoveryExtensions = serde_json::from_value(
            json!({"request_inbox":marker,"request_ids":{"kind":REQUEST_IDS_KIND},
                "world":{"kind":WORLD_READ_KIND,"view":"/world/view"}}),
        )
        .assert_value();
        assert!(extensions.request_inbox.is_none());
        assert!(extensions.request_ids.is_some());
        assert!(extensions.world.is_some());
    }
    let extensions: TargetDiscoveryExtensions =
        serde_json::from_value(json!({"request_inbox":{"kind":REQUEST_INBOX_KIND}})).assert_value();
    assert_eq!(
        extensions.request_inbox.assert_value().kind,
        REQUEST_INBOX_KIND
    );
}

#[test]
fn inbox_suspension_preserves_delivery_observations() {
    let request: RunObservationRequest<RunStatusParams> = serde_json::from_value(json!({
        "jsonrpc":"2.0", "id":1, "method":RUN_STATUS_METHOD,
        "params":{"runId":"run-1"}, "includeDeliveryStatus":true
    }))
    .assert_value();
    assert!(request.include_delivery_status);
    assert!(!request.include_provider_retries);

    let delivery: DeliveryStatus = serde_json::from_value(json!({
        "repository":"open-engine/zeroshot", "headBranch":"campaign",
        "headRevision":"0123456789abcdef0123456789abcdef01234567",
        "state":"pushed", "observedAt":1000
    }))
    .assert_value();
    let mut wire: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../protocol/openengine-cluster/v1/fixtures/native_v2_observation/suspended-inbox.json"
    )))
    .assert_value();
    wire["deliveryStatus"] = serde_json::to_value(&delivery).assert_value();
    let result: HostedRunStatusResult = serde_json::from_value(wire.clone()).assert_value();
    assert_eq!(result.delivery_status.as_deref(), Some(&delivery));
    assert_eq!(
        serde_json::to_value(result).assert_value()["status"],
        wire["status"]
    );
}

#[test]
fn inbox_suspension_round_trips_and_refuses_mixed_shapes() {
    let mut value = json!({"phase":"suspended","reason":"inbox","node":"receive","createdAt":1000,
        "inbox":{"occurrenceId":"occurrence-one","fromRunId":"018f5e78-7f95-7c22-8d98-3f15af20c991","warmUntil":2000,"dueAt":3000}});
    let status: RunStatus = serde_json::from_value(value.clone()).assert_value();
    assert_eq!(
        serde_json::from_value::<RunStatus>(serde_json::to_value(status).assert_value())
            .assert_value(),
        serde_json::from_value::<RunStatus>(value.clone()).assert_value()
    );
    value["wait"] = json!({"dueAt":3000});
    assert!(serde_json::from_value::<RunStatus>(value.clone()).is_err());
    value.as_object_mut().assert_value().remove("wait");
    value["reason"] = json!("wait");
    assert!(serde_json::from_value::<RunStatus>(value).is_err());
}
