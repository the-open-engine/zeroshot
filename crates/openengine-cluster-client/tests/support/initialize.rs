use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{json, Value};

/// The native fixture shares the exact current initialization shape with the server testkit.
pub fn initialize_result() -> Value {
    serde_json::to_value(openengine_cluster_protocol::InitializeResult::new(
        openengine_cluster_protocol::ServerCapabilities::default(),
        openengine_cluster_protocol::ClusterStatus::empty(),
    ))
    .assert_value()
}

pub fn initialize_reply(request: &Value) -> Option<String> {
    (request["method"] == "initialize").then(|| {
        json!({
            "jsonrpc":"2.0", "id":request["id"], "result": initialize_result()
        })
        .to_string()
    })
}
