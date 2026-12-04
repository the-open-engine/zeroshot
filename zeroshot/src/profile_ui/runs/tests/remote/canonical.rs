use super::*;
use crate::native_v2_observability::history::timeline::{
    RunHistoryTimeline, SurvivingLedgerRange, TimelinePageRequest,
};

struct Canonical<T>(T);
#[async_trait::async_trait]
impl<T: RunHistoryTransport> RunHistoryTransport for Canonical<T> {
    async fn canonical(&self) -> Result<bool, RunHistoryTransportError> {
        Ok(true)
    }
    async fn get(
        &self,
        request: RunHistoryRequest,
    ) -> Result<RunHistoryResponse, RunHistoryTransportError> {
        self.0.get(request).await
    }
}

async fn samples() -> (Fixture, Value, Value) {
    let fixture = Fixture::new().await;
    fixture.start(1).await;
    let definition = fixture.service.detail(&fixture.id).await.assert_value();
    let timeline = RunHistoryTimeline {
        revision: PositiveInteger::new(1).assert_value(),
        ranges: vec![SurvivingLedgerRange {
            part_id: fixture.id.clone(),
            after_cursor: initial_cursor(),
            through_cursor: Cursor::new(definition["cursor"].as_str().assert_value()),
        }],
    };
    let page = serde_json::from_value(fixture.service.page(&fixture.id, None).await.assert_value())
        .assert_value();
    let projected = timeline
        .page(
            TimelinePageRequest {
                run_id: &fixture.id,
                current_part: &fixture.id,
                offset: (0, initial_cursor()),
                head: None,
            },
            page,
        )
        .assert_value();
    let definition = timeline
        .definition(&fixture.id, &fixture.id, definition)
        .assert_value();
    (fixture, definition, projected)
}

async fn incompatible_response(value: &Value, id: &RunId, path: &str) {
    let runs = NativeRunHistory::transported(Arc::new(Canonical(fixed_transport(value))));
    let local = local_server_with_runs(runs).await;
    let response = ui_get(
        &reqwest::Client::new(),
        &local,
        &format!("/ui/api/runs/{}{path}", id.as_str()),
    )
    .send()
    .await
    .assert_value();
    assert!(!response.status().is_success());
    assert_eq!(
        response.json::<Value>().await.assert_value()["code"],
        "history_incompatible"
    );
}

#[tokio::test]
async fn canonical_history_checks_definitions_and_pages_before_forwarding() {
    let (fixture, definition, page) = samples().await;
    for (path, value) in [
        ("/projectionVersion", json!(2)),
        (
            "/history/cursor",
            json!(format!("{}@v2:99", fixture.id.as_str())),
        ),
    ] {
        let mut invalid = definition.clone();
        *invalid.pointer_mut(path).assert_value() = value;
        incompatible_response(&invalid, &fixture.id, "").await;
    }
    let mut missing = page.clone();
    missing.as_object_mut().assert_value().remove("nextCursor");
    for path in ["/history", "/events"] {
        incompatible_response(&missing, &fixture.id, path).await;
    }
    let mut unordered = page.clone();
    unordered["events"].as_array_mut().assert_value().reverse();
    let mut incomplete = page.clone();
    incomplete["complete"] = json!(false);
    let mut no_finished = page.clone();
    no_finished
        .as_object_mut()
        .assert_value()
        .remove("finished");
    let mut control = page.clone();
    control["control"] = json!([{
        "cursor":"v2:99", "runCursor":format!("{}@v2:99", fixture.id.as_str()), "partId":fixture.id,
        "node":"worker", "mapIndices":[], "visitId":"worker", "state":"entered"
    }]);
    for invalid in [unordered, incomplete, no_finished, control] {
        incompatible_response(&invalid, &fixture.id, "/history").await;
    }
    // Saved authored documents are observed, never admitted against a newer worker schema.
    let mut archived = definition;
    archived["snapshot"] = json!({"legacy":"accumulated execution data"});
    archived["graph"] = json!({"workerOwned":{"version":7}});
    archived["runtime"]["retainedWorkerSetting"] = json!(true);
    let runs = NativeRunHistory::transported(Arc::new(Canonical(fixed_transport(&archived))));
    let local = local_server_with_runs(runs).await;
    let response = ui_get(
        &reqwest::Client::new(),
        &local,
        &format!("/ui/api/runs/{}", fixture.id.as_str()),
    )
    .send()
    .await
    .assert_value();
    assert_eq!(response.status(), StatusCode::OK);
    let received = response.json::<Value>().await.assert_value();
    assert_eq!(received["graph"], archived["graph"]);
    assert!(received.get("snapshot").is_none());
}

#[tokio::test]
async fn canonical_history_reports_a_malformed_reconnect_page_as_an_error() {
    let (fixture, definition, page) = samples().await;
    let mut invalid = page.clone();
    invalid.as_object_mut().assert_value().remove("nextCursor");
    let transport = ScriptedTransport {
        bodies: Arc::new(Mutex::new(
            [page, definition.clone(), invalid, definition]
                .into_iter()
                .map(|value| serde_json::to_vec(&value).assert_value())
                .collect(),
        )),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let local = local_server_with_runs(NativeRunHistory::transported(Arc::new(Canonical(
        transport,
    ))))
    .await;
    let response = history_stream(&reqwest::Client::new(), &local.origin, &fixture.id).await;
    let body = tokio::time::timeout(Duration::from_secs(5), response.text())
        .await
        .assert_value()
        .assert_value();
    assert!(body.contains("event: history"), "{body}");
    assert!(
        body.contains("event: history_error") && body.contains("history_incompatible"),
        "{body}"
    );
}
