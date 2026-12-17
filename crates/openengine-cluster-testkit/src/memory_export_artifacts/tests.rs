use super::*;

#[test]
fn shared_memory_export_vectors_conform_in_both_directions() {
    let artifacts = artifacts();
    let fixture = artifacts
        .iter()
        .find(|artifact| {
            artifact
                .relative_path
                .ends_with("fixtures/memory-export.json")
        })
        .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&fixture.bytes).unwrap();
    for request in
        std::iter::once(&value["request"]).chain(value["valid_requests"].as_array().unwrap())
    {
        let decoded: MemoryExportRequest = serde_json::from_value(request.clone()).unwrap();
        decoded.validate().unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), *request);
    }
    let response: MemoryExportResponse = serde_json::from_value(value["response"].clone()).unwrap();
    response.validate(&Default::default()).unwrap();
    assert_eq!(serde_json::to_value(response).unwrap(), value["response"]);
    for case in value["valid_cases"].as_array().unwrap() {
        let request: MemoryExportRequest = serde_json::from_value(case["request"].clone()).unwrap();
        let response: MemoryExportResponse =
            serde_json::from_value(case["response"].clone()).unwrap();
        response.validate(&request).unwrap();
    }
    for request in value["invalid_request_json"].as_array().unwrap() {
        assert!(
            serde_json::from_str::<MemoryExportRequest>(request.as_str().unwrap())
                .map_or(true, |request| request.validate().is_err())
        );
    }
    for response in value["invalid_response_json"].as_array().unwrap() {
        assert!(
            serde_json::from_str::<MemoryExportResponse>(response.as_str().unwrap())
                .map_or(true, |response| response
                    .validate(&Default::default())
                    .is_err())
        );
    }
}
