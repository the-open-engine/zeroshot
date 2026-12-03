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

#[test]
fn checkpoint_inventory_rejects_duplicate_removed_and_out_of_order_selections() {
    let point = |id, sequence| {
        json!({
            "checkpointId":id, "sequence":sequence, "node":"work",
            "mapIndices":[], "loopIterations":[], "createdAt":1000,
        })
    };
    let first = point("C1", 1);
    let last = point("C4", 4);
    for wire in [
        json!({"runId":"R","checkpoints":[]}),
        json!({"runId":"R","checkpoints":[first,last],"nextAfter":"C4"}),
    ] {
        let page: HostedRunCheckpointsResult = serde_json::from_value(wire).unwrap();
        assert!(page.validate().is_ok());
    }
    for wire in [
        json!({"runId":"R","checkpoints":[],"nextAfter":"C4"}),
        json!({"runId":"R","checkpoints":[first,last],"nextAfter":"removed"}),
        json!({"runId":"R","checkpoints":[last,first]}),
        json!({"runId":"R","checkpoints":[first,point("C4",1)]}),
        json!({"runId":"R","checkpoints":[first,point("C1",4)]}),
    ] {
        let page: HostedRunCheckpointsResult = serde_json::from_value(wire).unwrap();
        assert!(page.validate().is_err());
    }
    let oversized = json!({"runId":"R","checkpoints":vec![first;101]});
    assert!(serde_json::from_value::<HostedRunCheckpointsResult>(oversized).is_err());
}

#[test]
fn recovery_debug_keeps_retry_identity_without_credential_values() {
    let wire = json!({
        "runId":"logical", "partId":"pinned", "operationKey":"retained-key",
        "from":{"kind":"checkpoint","checkpointId":"C1"},
        "connections":{"registry":{"TOKEN":"connection-secret"}},
        "githubToken":"github-secret",
        "gitCredentials":{"kind":"https","username":"writer","password":"transport-secret"},
    });
    let params: HostedRunResumeParams = serde_json::from_value(wire.clone()).unwrap();
    assert!(params.validate().is_ok());
    let debug = format!("{params:?}");
    for identity in ["logical", "pinned", "retained-key", "C1", "registry"] {
        assert!(debug.contains(identity), "{identity}");
    }
    for credential in ["connection-secret", "github-secret", "transport-secret"] {
        assert!(!debug.contains(credential));
    }
    assert_eq!(serde_json::to_value(params).unwrap(), wire);
}
