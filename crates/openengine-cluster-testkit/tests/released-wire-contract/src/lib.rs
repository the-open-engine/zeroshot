//! Immutable pre-workspace main and v17.1.1 controls; pinned sources stay unmodified.
#[cfg(test)]
mod pre_workspace_main;
#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use openengine_cluster_client::{ClusterClient, ClientError, NdjsonTransport, WebSocketTransport};
    use openengine_cluster_server::watch::fixtures::{self as current, FixtureBackend, FixtureStore};
    use openengine_cluster_protocol::{RunId, PROTOCOL_VERSION};
    use released_server::watch::fixtures as old;
    use serde_json::json;

    fn rejected(error: released_client::ClientError) {
        let released_client::ClientError::Rpc(error) = error else {
            panic!("initialization must fail before run payload decoding: {error}");
        };
        assert!(
            error
                .message
                .contains("upgrade the Zeroshot client and server together")
        );
        assert_eq!(error.code, released_protocol::APPLICATION_ERROR);
        let data = error.data.expect("domain error");
        assert_eq!(data.code, "UNSUPPORTED_PROTOCOL_VERSION");
        assert_eq!(
            data.details,
            Some(json!({
                "requestedProtocolVersion": "openengine.cluster/v2",
                "supportedProtocolVersion": PROTOCOL_VERSION,
            }))
        );
    }

    #[tokio::test]
    async fn released_client_is_rejected_at_ndjson_and_websocket_initialization() {
        assert_eq!(released_protocol::PROTOCOL_VERSION, "openengine.cluster/v2");
        let backend = || {
            FixtureBackend::new(Arc::new(FixtureStore::new(
                RunId::new("unused"),
                Vec::new(),
                8,
            )))
        };
        let (write, read, server) = current::spawn_ndjson(backend());
        let transport = released_client::NdjsonTransport::new(read, write);
        let client = released_client::ClusterClient::new(&transport);
        rejected(
            client
                .initialize()
                .await
                .expect_err("incompatible released client"),
        );
        drop(transport);
        current::await_ndjson_shutdown(server).await;

        let (socket, server) = current::spawn_websocket(backend()).await;
        let transport = released_client::WebSocketTransport::new(socket);
        let client = released_client::ClusterClient::new(&transport);
        rejected(
            client
                .initialize()
                .await
                .expect_err("incompatible released client"),
        );
        drop(transport);
        current::await_websocket_shutdown(server).await;
    }

    fn upgrade(error: ClientError) {
        assert!(
            error
                .to_string()
                .contains("upgrade the Zeroshot client and server together")
        );
        let ClientError::Rpc(error) = error else {
            panic!("expected protocol rejection");
        };
        let data = error.data.expect("domain error");
        assert_eq!(data.code, "UNSUPPORTED_PROTOCOL_VERSION");
        assert_eq!(
            data.details,
            Some(json!({
                "requestedProtocolVersion": PROTOCOL_VERSION,
                "supportedProtocolVersion": "openengine.cluster/v2",
            }))
        );
    }

    #[tokio::test]
    async fn current_client_stops_at_released_server_initialization_on_both_transports() {
        let backend = || {
            old::FixtureBackend::new(Arc::new(old::FixtureStore::new(
                released_protocol::RunId::new("unused"),
                Vec::new(),
                8,
            )))
        };
        let (write, read, server) = old::spawn_ndjson(backend());
        let transport = NdjsonTransport::new(read, write);
        upgrade(
            ClusterClient::new(&transport)
                .initialize()
                .await
                .expect_err("old server"),
        );
        drop(transport);
        old::await_ndjson_shutdown(server).await;
        let (socket, server) = old::spawn_websocket(backend()).await;
        let transport = WebSocketTransport::new(socket);
        upgrade(
            ClusterClient::new(&transport)
                .initialize()
                .await
                .expect_err("old server"),
        );
        drop(transport);
        old::await_websocket_shutdown(server).await;
    }

    #[test]
    fn released_continuation_keeps_its_storage_identity_and_is_refused_as_v5_wire() {
        let prior = released_protocol::RunVector {
            id: released_protocol::VectorId::new("continuation-1").unwrap(),
            run_id: released_protocol::RunId::new("successor"),
            created_at: released_protocol::UnixTimestampMillis::new(42).unwrap(),
            content: released_protocol::RunVectorContent::Continuation {
                resumed_from: released_protocol::RunId::new("root"),
            },
        };
        let stored = serde_json::to_value(prior).unwrap();
        let legacy: released_protocol::RunVector = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(serde_json::to_value(legacy).unwrap(), stored);
        assert_eq!(stored["runId"], "successor");
        assert_eq!(stored["resumedFrom"], "root");
        // Native storage has its own legacy decoder; a v5 public reader is never that adapter.
        assert!(serde_json::from_value::<openengine_cluster_protocol::RunVector>(stored).is_err());
    }
}

#[cfg(test)]
mod world_read {
    #[test]
    fn released_discovery_readers_ignore_world_extension() {
        let mut document = openengine_cluster_protocol::TargetDiscoveryDocument::direct(
            openengine_cluster_protocol::TargetAuthentication::PrivateCapability,
        );
        document.extensions.world = Some(openengine_cluster_protocol::TargetWorldDiscovery {
            kind: openengine_cluster_protocol::WORLD_READ_KIND.into(),
            view: "/world/v1/view".into(), changes: Some("/world/v1/changes".into()),
            repository: Some("/world/v1/repository".into()), execution_history: Some("/world/v1/history".into()),
        });
        let wire = serde_json::to_value(document).unwrap();
        // Read the additive boundary directly: old document versions independently refuse v6.
        let released: released_protocol::TargetDiscoveryExtensions = serde_json::from_value(wire["extensions"].clone()).unwrap();
        let base: base_protocol::TargetDiscoveryExtensions = serde_json::from_value(wire["extensions"].clone()).unwrap();
        assert!(released.is_empty());
        assert!(base.is_empty());
    }
}

#[cfg(test)]
mod pre_request_values;

#[cfg(test)]
mod selected_logs_compatibility {
    use openengine_cluster_protocol as current;
    #[test]
    fn legacy_log_readers_accept_unselected_requests_and_receipts() {
        let params = serde_json::to_value(current::RunLogsParams::new(current::RunId::new("run-1"))).unwrap();
        let result = serde_json::to_value(current::RunLogsResult {
            subscription_id: current::SubscriptionId::new("logs-1"),
            run_id: current::RunId::new("run-1"), at_cursor: current::Cursor::new("v2:0"),
            through_cursor: None,
        }).unwrap();
        serde_json::from_value::<prior_protocol::RunLogsParams>(params.clone()).unwrap();
        serde_json::from_value::<prior_protocol::RunLogsResult>(result.clone()).unwrap();
        serde_json::from_value::<released_protocol::RunLogsParams>(params).unwrap();
        serde_json::from_value::<released_protocol::RunLogsResult>(result).unwrap();
        let mut discovery = current::TargetDiscoveryDocument::direct(current::TargetAuthentication::None);
        discovery.extensions.log_selection = Some(current::TargetLogSelectionDiscovery { kind: current::LOG_SELECTION_KIND.into() });
        let wire = serde_json::to_value(discovery).unwrap();
        serde_json::from_value::<prior_protocol::TargetDiscoveryExtensions>(wire["extensions"].clone()).unwrap();
        serde_json::from_value::<released_protocol::TargetDiscoveryExtensions>(wire["extensions"].clone()).unwrap();
    }
}
