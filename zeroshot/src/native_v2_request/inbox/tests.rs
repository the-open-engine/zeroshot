use super::*;
use openengine_cluster_testkit::assertions::AssertValue;

pub(crate) fn waiter(name: &str) -> Value {
    json!({"kind":"verifier","name":name,"worker":INBOX_WORKER_REF,
        "input":input_schema().assert_value(),"output":output_schema().assert_value(),
        "signals":signal_labels().assert_value(),"diagnostic":crate::native_v2_wait::diagnostic_schema().assert_value(),
        "inputBindings":[],"writeBindings":[],"attempts":1})
}

#[test]
fn inbox_filter_accepts_only_canonical_child_ids_without_access_overrides() {
    assert_eq!(filter(&json!({})).assert_value(), None);
    let child = "018f5e78-7f95-7c22-8d98-3f15af20c991";
    assert_eq!(
        filter(&json!({"fromRunId":child})).assert_value(),
        Some(RunId::new(child))
    );
    for input in [
        json!(null),
        json!({"fromRunId":null}),
        json!({"fromRunId":"part-1"}),
        json!({"fromRunId":child,"access":"admin"}),
        json!({"ownerId":child}),
    ] {
        assert!(filter(&input).is_err());
    }
}

#[test]
fn inbox_host_outcomes_round_trip_strictly_including_opaque_request_ids() {
    for value in [
        json!({"occurrenceId":"visit","status":"pending"}),
        json!({"occurrenceId":"visit","status":"timeout"}),
        json!({"occurrenceId":"visit","status":"received","runId":"018f5e78-7f95-7c22-8d98-3f15af20c991","requestId":"-opaque-request"}),
    ] {
        let selection: InboxWaitSelection = serde_json::from_value(value.clone()).assert_value();
        assert_eq!(serde_json::to_value(selection).assert_value(), value);
        let mut extra = value;
        extra["ownerId"] = json!("other");
        assert!(serde_json::from_value::<InboxWaitSelection>(extra).is_err());
    }
    for value in [
        json!({"occurrenceId":"visit","status":"timeout","runId":"child"}),
        json!({"occurrenceId":"visit","status":"received","runId":"child"}),
        json!({"occurrenceId":"visit","status":"pending","requestId":"request"}),
    ] {
        assert!(serde_json::from_value::<InboxWaitSelection>(value).is_err());
    }
}
