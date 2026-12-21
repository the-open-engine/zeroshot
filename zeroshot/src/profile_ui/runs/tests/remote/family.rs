//! An obsolete physical archive cannot be used as a v5 browser history authority.
use super::*;

struct LegacyArchive {
    calls: Arc<std::sync::atomic::AtomicUsize>,
}
#[async_trait::async_trait]
impl RunHistoryTransport for LegacyArchive {
    async fn get(
        &self,
        _: RunHistoryRequest,
    ) -> Result<RunHistoryResponse, RunHistoryTransportError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        panic!("v5 must refuse an obsolete archive before reading private records")
    }
}

#[tokio::test]
async fn obsolete_archive_is_refused_before_private_listing_or_named_reads() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let server = local_server_with_runs(NativeRunHistory::transported(Arc::new(LegacyArchive {
        calls: calls.clone(),
    })))
    .await;
    let id = uuid::Uuid::now_v7();
    let client = reqwest::Client::new();
    for path in [
        String::new(),
        format!("/{id}"),
        format!("/{id}/history"),
        format!("/{id}/events"),
    ] {
        let response = ui_get(&client, &server, &format!("/ui/api/runs{path}"))
            .send()
            .await
            .assert_value();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(
            response.json::<Value>().await.assert_value()["code"],
            "history_incompatible"
        );
    }
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
}
