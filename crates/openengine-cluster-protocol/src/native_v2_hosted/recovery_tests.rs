use super::*;
use serde_json::json;
#[test]
fn generic_and_addressed_requests_have_distinct_v2_identities() {
    let default = json!({"runId":"R","operationKey":"retry"});
    let params: HostedRunResumeParams = serde_json::from_value(default.clone()).unwrap();
    assert!(params.validate().is_ok());
    assert_eq!(serde_json::to_value(params).unwrap(), default);
    for wire in [
        json!({"runId":"R"}),
        json!({"runId":"R","from":{"kind":"answer","signals":{},"output":{}}}),
    ] {
        assert!(
            serde_json::from_value::<HostedRunResumeParams>(wire)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    let answer = json!({"runId":"R","from":{"kind":"answer","requestId":"Q","signals":{"choice":"yes"},"output":{}}});
    assert!(
        serde_json::from_value::<HostedRunResumeParams>(answer.clone())
            .unwrap()
            .validate()
            .is_ok()
    );
    let mut mixed = answer;
    mixed["operationKey"] = json!("wrong-domain");
    assert!(
        serde_json::from_value::<HostedRunResumeParams>(mixed)
            .unwrap()
            .validate()
            .is_err()
    );
    let old = json!({"runId":"R","partId":"P","successorPartId":"N","operationKey":"K"});
    assert!(serde_json::from_value::<HostedRunResumeParams>(old).is_err());
}
#[test]
fn v2_checkpoint_page_has_only_logical_identity_and_remains_bounded() {
    let empty = json!({"runId":"R","checkpoints":[]});
    let page: HostedRunCheckpointsResult = serde_json::from_value(empty.clone()).unwrap();
    assert_eq!(serde_json::to_value(page).unwrap(), empty);
    let mut old = empty;
    old["partId"] = json!("private");
    assert!(serde_json::from_value::<HostedRunCheckpointsResult>(old).is_err());
}
