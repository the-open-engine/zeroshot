//! Negotiate the current contract before testing an initialized connection's operations.
pub async fn initialize<B: openengine_cluster_server::ClusterBackend>(
    dispatcher: &openengine_cluster_server::Dispatcher<B>,
) {
    let response = dispatcher
        .dispatch_decoded(
            openengine_cluster_protocol::RequestId::Integer(-1),
            "initialize",
            serde_json::json!({"protocolVersion":openengine_cluster_protocol::PROTOCOL_VERSION}),
        )
        .await;
    let value: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert!(value.get("error").is_none(), "{response}");
}
