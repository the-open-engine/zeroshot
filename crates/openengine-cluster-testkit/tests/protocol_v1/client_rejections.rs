use super::*;

struct FixedResponseTransport(String, bool);

#[async_trait]
impl JsonRpcTransport for FixedResponseTransport {
    async fn request(&self, request: String) -> Result<String, TransportError> {
        let mut response: serde_json::Value = serde_json::from_str(&self.0).assert_value();
        if self.1 && response.get("id").is_some_and(|id| !id.is_null()) {
            let request: serde_json::Value = serde_json::from_str(&request).assert_value();
            response["id"] = request["id"].clone();
        }
        Ok(response.to_string())
    }
}

fn initialize_response(id: &str, version: &str) -> String {
    format!(
        concat!(
            r#"{{"jsonrpc":"2.0",{id}"result":{{"protocolVersion":"{version}","#,
            r#""capabilities":{{}},"status":{{"phase":"empty","observedGeneration":null,"#,
            r#""currentRunId":null,"atCursor":null}}}}}}"#
        ),
        id = id,
        version = version
    )
}

#[tokio::test]
async fn client_rejects_a_response_with_the_wrong_id() {
    let client = ClusterClient::new(FixedResponseTransport(
        initialize_response(r#""id":"wrong-response-id","#, PROTOCOL_VERSION),
        false,
    ));

    let error = client.initialize().await.assert_error();
    let rejected = matches!(
        error,
        ClientError::InvalidResponse(message) if message.contains("id mismatch")
    );
    assert!(rejected);
}

#[tokio::test]
async fn client_rejects_a_success_with_the_wrong_protocol_version() {
    let client = ClusterClient::new(FixedResponseTransport(
        initialize_response(r#""id":1,"#, "openengine.cluster/v0"),
        true,
    ));

    let error = client.initialize().await.assert_error();
    let rejected = matches!(
        error,
        ClientError::InvalidResponse(message) if message.contains("protocol version mismatch")
    );
    assert!(rejected);
}

#[tokio::test]
async fn client_rejects_a_success_that_does_not_echo_the_requested_version() {
    let client = ClusterClient::new(FixedResponseTransport(
        initialize_response(r#""id":1,"#, PROTOCOL_VERSION),
        true,
    ));

    let error = client
        .initialize_with_version("openengine.cluster/v0")
        .await
        .assert_error();
    let rejected = matches!(
        error,
        ClientError::InvalidResponse(message)
            if message.contains("requested openengine.cluster/v0")
                && message.contains(&format!("received {PROTOCOL_VERSION}"))
    );
    assert!(rejected);
}

#[tokio::test]
async fn client_rejects_success_responses_without_a_non_null_id() {
    for response in [
        initialize_response("", PROTOCOL_VERSION),
        initialize_response(r#""id":null,"#, PROTOCOL_VERSION),
    ] {
        let client = ClusterClient::new(FixedResponseTransport(response, true));
        assert!(matches!(
            client.initialize().await.assert_error(),
            ClientError::InvalidResponse(_)
        ));
    }
}
