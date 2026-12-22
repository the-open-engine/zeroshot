use openengine_cluster_protocol::*;
use serde_json::json;

fn page() -> HostedRunListPageResult {
    serde_json::from_value(json!({
        "runs":[{"runId":"public-1","title":"Queued","size":"medium",
            "atCursor":"opaque:1","status":{"phase":"queued"}}],
        "nextCursor":"opaque_cursor-1"
    }))
    .unwrap()
}

#[test]
fn page_envelope_is_strict_and_field_order_independent() {
    let expected = page();
    let wire = format!(
        r#"{{"nextCursor":"opaque_cursor-1","r\u0075ns":{}}}"#,
        serde_json::to_string(&expected.runs).unwrap()
    );
    let decoded: HostedRunListPageResult = bounded_json_from_slice(wire.as_bytes()).unwrap();
    assert_eq!(decoded, expected);
    let duplicate = serde_json::to_string(&expected.runs[0]).unwrap().replacen(
        "\"runId\":",
        "\"runId\":\"duplicate\",\"runId\":",
        1,
    );
    assert!(
        bounded_json_from_slice::<HostedRunListPageResult>(
            format!(r#"{{"runs":[{duplicate}]}}"#).as_bytes()
        )
        .is_err()
    );
    let mut exhausted = expected.clone();
    exhausted.next_cursor = None;
    assert_eq!(
        serde_json::to_vec(&exhausted).unwrap(),
        serde_json::to_vec(&HostedRunListResult {
            runs: exhausted.runs.clone()
        })
        .unwrap()
    );
    for invalid in [
        r#"{}"#,
        r#"[]"#,
        r#"{"runs":[],"extra":true}"#,
        r#"{"runs":[],"runs":[]}"#,
        r#"{"runs":[],"nextCursor":"a","nextCursor":"b"}"#,
        r#"{"runs":[],"nextCursor":null}"#,
        r#"{"runs":[],"nextCursor":""}"#,
        r#"{"runs":[],"nextCursor":"padded="}"#,
        r#"{"runs":[]}{}"#,
        r#"{"runs":[{"runId":"a","runId":"b"}]}"#,
    ] {
        assert!(
            bounded_json_from_slice::<HostedRunListPageResult>(invalid.as_bytes()).is_err(),
            "{invalid}"
        );
    }
    // The frozen legacy result and OECP params do not acquire pagination fields.
    assert!(
        serde_json::from_value::<HostedRunListResult>(serde_json::to_value(expected).unwrap())
            .is_err()
    );
    assert!(serde_json::from_value::<RunListParams>(json!({"limit":20})).is_err());
}

#[test]
fn page_bounds_duplicates_and_progress_are_validated_before_use() {
    let mut page = page();
    let mut params = HostedRunListPageParams::default();
    assert_eq!(params.effective_limit(), 20);
    page.validate(&params).unwrap();
    params.cursor = page.next_cursor.clone();
    assert!(page.validate(&params).unwrap_err().contains("advance"));
    params.cursor = None;
    page.runs.push(page.runs[0].clone());
    assert!(page.validate(&params).unwrap_err().contains("duplicate"));
    params.limit = Some(1);
    assert!(page.validate(&params).unwrap_err().contains("limit"));
    page.runs.clear();
    assert!(page.validate(&params).unwrap_err().contains("advance"));
    page.next_cursor = None;
    page.validate(&params).unwrap();
    assert_eq!(
        serde_json::to_vec(&page).unwrap(),
        serde_json::to_vec(&HostedRunListResult {
            runs: page.runs.clone()
        })
        .unwrap()
    );
    for limit in [0, 51, u32::MAX] {
        params.limit = Some(limit);
        assert!(params.validate().is_err());
    }
    params.limit = Some(50);
    params.validate().unwrap();
    for cursor in [
        "".to_owned(),
        "a".repeat(513),
        "é".into(),
        "a=".into(),
        "a+b".into(),
        "a/b".into(),
        "a b".into(),
    ] {
        assert!(!valid_hosted_run_list_cursor(&cursor));
    }
    assert!(valid_hosted_run_list_cursor(&"x".repeat(512)));
    assert!(valid_hosted_run_list_cursor("AZaz09_-"));
}

#[test]
fn optional_page_discovery_does_not_break_other_capabilities() {
    let valid = json!({"hosted_run_list_page":{
        "kind":HOSTED_RUN_LIST_PAGE_KIND,"route":HOSTED_RUN_LIST_PAGE_ROUTE
    }});
    let extension: TargetDiscoveryExtensions = serde_json::from_value(valid).unwrap();
    assert!(!extension.is_empty());
    assert!(extension.hosted_run_list_page.is_some());
    for marker in [
        json!(null),
        json!([]),
        json!(true),
        json!({"kind":HOSTED_RUN_LIST_PAGE_KIND}),
        json!({"kind":HOSTED_RUN_LIST_PAGE_KIND,"route":HOSTED_RUN_LIST_PAGE_ROUTE,"extra":true}),
    ] {
        let extension: TargetDiscoveryExtensions = serde_json::from_value(json!({
            "hosted_run_list_page":marker, "run_vectors":{"kind":RUN_VECTORS_KIND}
        }))
        .unwrap();
        assert!(extension.hosted_run_list_page.is_none());
        assert!(extension.run_vectors.is_some());
    }
    let duplicate = format!(
        r#"{{"hosted_run_list_page":{{"kind":"{HOSTED_RUN_LIST_PAGE_KIND}","route":"/native-v2/runs","route":"{HOSTED_RUN_LIST_PAGE_ROUTE}"}}}}"#
    );
    let extension: TargetDiscoveryExtensions = serde_json::from_str(&duplicate).unwrap();
    assert!(extension.hosted_run_list_page.is_none());
}

#[test]
fn page_preserves_current_request_values_and_delivery_observations() {
    let values: serde_json::Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/request-values.json")).unwrap();
    let delivery: serde_json::Value = serde_json::from_str(include_str!(
        "../../../protocol/openengine-cluster/v1/fixtures/native_v2_observation/delivery-status.json"
    ))
    .unwrap();
    let mut wire = serde_json::to_value(page()).unwrap();
    wire["runs"][0]["deliveryStatus"] = delivery["response"]["result"]["deliveryStatus"].clone();
    wire["runs"][0]["status"] = json!({
        "phase":"suspended", "reason":"request", "node":"approval", "createdAt":1000,
        "request":{
            "id":"approval", "text":"Approve?", "values":values,
            "signals":{"decision":["approved","rejected"]},
            "output":{"kind":"record","fields":{}}, "expiresAt":2000
        },
        "metadata":{}
    });
    let decoded: HostedRunListPageResult =
        bounded_json_from_slice(&serde_json::to_vec(&wire).unwrap()).unwrap();
    decoded
        .validate(&HostedRunListPageParams::default())
        .unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), wire);
}

#[test]
fn page_preserves_inbox_suspensions_and_sibling_discovery() {
    let inbox: serde_json::Value = serde_json::from_str(include_str!(
        "../../../protocol/openengine-cluster/v1/fixtures/native_v2_observation/suspended-inbox.json"
    ))
    .unwrap();
    let wire = json!({"runs":[inbox], "nextCursor":"older_page"});
    let decoded: HostedRunListPageResult =
        bounded_json_from_slice(&serde_json::to_vec(&wire).unwrap()).unwrap();
    decoded
        .validate(&HostedRunListPageParams::default())
        .unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), wire);
    let extensions: TargetDiscoveryExtensions = serde_json::from_value(json!({
        "request_inbox":{"kind":REQUEST_INBOX_KIND},
        "hosted_run_list_page":{
            "kind":HOSTED_RUN_LIST_PAGE_KIND,"route":HOSTED_RUN_LIST_PAGE_ROUTE
        }
    }))
    .unwrap();
    assert!(extensions.request_inbox.is_some());
    assert!(extensions.hosted_run_list_page.is_some());
}
