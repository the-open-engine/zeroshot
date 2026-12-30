use super::*;

#[test]
fn generated_page_vectors_match_the_public_dto_and_schema() {
    let artifacts = artifacts();
    let schema: serde_json::Value = serde_json::from_slice(&artifacts[0].bytes).unwrap();
    let fixture: serde_json::Value = serde_json::from_slice(&artifacts[1].bytes).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for name in ["response", "final_response"] {
        let page: HostedRunListPageResult = serde_json::from_value(fixture[name].clone()).unwrap();
        page.validate(&Default::default()).unwrap();
        assert_eq!(serde_json::to_value(&page).unwrap(), fixture[name]);
        assert!(validator.is_valid(&json!({"discovery":fixture["discovery"], "response":page})));
    }
    for invalid in [
        json!(null),
        json!(""),
        json!("with=padding"),
        json!("x".repeat(513)),
    ] {
        let mut response = fixture["response"].clone();
        response["nextCursor"] = invalid;
        assert!(serde_json::from_value::<HostedRunListPageResult>(response.clone()).is_err());
        assert!(
            !validator.is_valid(&json!({"discovery":fixture["discovery"], "response":response}))
        );
    }
    assert!(fixture["response"]["runs"][0].get("partId").is_none());
    assert!(
        fixture["response"]["runs"][0]
            .get("currentPartId")
            .is_none()
    );
}
