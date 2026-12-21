use super::*;
use super::super::lineage::{rewind, rewind_fixture};
use crate::native_v2_observability::history::timeline::{
    RunHistoryTimeline, SurvivingLedgerRange, TimelinePageRequest,
};

mod feed;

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

pub(super) async fn samples() -> (Fixture, Value, Value) {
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
        ("/projectionVersion", json!(3)),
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
    let repeated = unordered["events"][0].clone();
    unordered["events"]
        .as_array_mut()
        .assert_value()
        .push(repeated);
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

/// The Platform's two history surfaces. The run's timeline is read over HTTP from a real local
/// history; each part's own definition comes from a separate physical route.
struct Platform {
    timeline: HttpRunHistoryTransport,
    part_reply: Mutex<Option<(StatusCode, Value)>>,
    part_reads: Mutex<Vec<RunId>>,
    /// Held by a test while it changes the history, so that no read sees the change half made.
    turn: tokio::sync::Mutex<()>,
}

#[async_trait::async_trait]
impl RunHistoryTransport for Platform {
    async fn canonical(&self) -> Result<bool, RunHistoryTransportError> {
        Ok(true)
    }
    async fn get(
        &self,
        request: RunHistoryRequest,
    ) -> Result<RunHistoryResponse, RunHistoryTransportError> {
        let _turn = self.turn.lock().await;
        let RunHistoryRequest::DefinitionAt { id, .. } = &request else {
            return self.timeline.get(request).await;
        };
        self.part_reads.lock().assert_value().push(id.clone());
        let scripted = self.part_reply.lock().assert_value().clone();
        let (status, body) = match scripted {
            Some(reply) => reply,
            None => return self.timeline.get(request).await,
        };
        RunHistoryResponse::new(status.as_u16(), serde_json::to_vec(&body).assert_value())
    }
}

struct Proxied {
    fixture: Fixture,
    upstream: tokio::task::JoinHandle<()>,
    platform: Arc<Platform>,
    proxy: LocalServer,
}

impl Drop for Proxied {
    fn drop(&mut self) {
        self.upstream.abort();
    }
}

/// Serves the fixture's local history and a second UI server that reads it as a remote run.
async fn proxied(fixture: Fixture) -> Proxied {
    let (address, upstream) = serve_local_ui(&fixture).await;
    let mut timeline = HttpRunHistoryTransport::new(&format!("http://{address}"));
    timeline.canonical = true;
    let platform = Arc::new(Platform {
        timeline,
        part_reply: Mutex::new(None),
        part_reads: Mutex::new(Vec::new()),
        turn: tokio::sync::Mutex::new(()),
    });
    let proxy = local_server_with_runs(NativeRunHistory::transported(platform.clone())).await;
    Proxied {
        fixture,
        upstream,
        platform,
        proxy,
    }
}

/// A run rewound across executions: its first part survives up to the cut, its middle part is
/// discarded and its newest part replays from the cut.
async fn rewound() -> (Fixture, RunId, RunId) {
    let (fixture, middle, prior, cut) = rewind_fixture().await;
    let current = rewind(&fixture, &middle, &prior, &cut).await;
    (fixture, middle, current)
}

async fn fixed(transport: FixedTransport) -> LocalServer {
    local_server_with_runs(NativeRunHistory::transported(Arc::new(Canonical(
        transport,
    ))))
    .await
}

async fn read(server: &LocalServer, path: &str) -> (StatusCode, Value) {
    let response = ui_get(
        &reqwest::Client::new(),
        server,
        &format!("/ui/api/runs{path}"),
    )
    .send()
    .await
    .assert_value();
    (response.status(), response.json().await.assert_value())
}

async fn listed(list: &Value) -> (StatusCode, Value) {
    let local = fixed(fixed_transport(list)).await;
    read(&local, "").await
}

#[tokio::test]
async fn a_remote_run_list_passes_through_and_leaves_rows_without_history_unchecked() {
    let fixture = Fixture::new().await;
    fixture.start(1).await;
    let unreadable = RunId::new(uuid::Uuid::now_v7().to_string());
    std::fs::create_dir(fixture.root.join("runs").join(unreadable.as_str())).assert_value();
    let remote = proxied(fixture).await;
    let (status, mut list) = read(&remote.proxy, "").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    // An empty local directory cannot attest to an original public submission.
    assert_eq!(list["runs"].as_array().assert_value().len(), 1);
    assert!(!list.to_string().contains(unreadable.as_str()));
    // A remote authority can retain an authorized submission after its history expires.
    list["runs"].as_array_mut().assert_value().push(json!({
        "runId":unreadable,"historyAvailable":false
    }));
    let (status, list) = listed(&list).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let rows = list["runs"].as_array().assert_value();
    assert_eq!(rows.len(), 2, "{list}");
    let row = |id: &RunId| {
        rows.iter()
            .find(|row| row["runId"] == json!(id))
            .assert_value()
    };
    // This row has no revision or ranges. Checking it like the other one would refuse the list.
    let without_history = row(&unreadable);
    assert_eq!(without_history["historyAvailable"], false);
    assert!(without_history.get("historyRevision").is_none());
    let readable = row(&remote.fixture.id);
    assert_eq!(readable["historyAvailable"], true);
    assert_eq!(readable["historyRevision"], 1);
    assert!(readable.get("ledgerRanges").is_none());
    assert!(!list.to_string().contains("currentPartId"));
    assert!(list["nextCursor"].is_null());
}

#[tokio::test]
async fn a_remote_run_list_refuses_a_bad_cursor_before_asking_and_forwards_a_valid_one() {
    let empty = json!({"runs":[],"nextCursor":null});
    let transport = fixed_transport(&empty);
    let routes = transport.routes.clone();
    let local = fixed(transport).await;
    for (query, status, code) in [
        (
            "?after=v2%3A0&after=v2%3A1",
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
        ),
        ("?unknown=value", StatusCode::BAD_REQUEST, "invalid_cursor"),
        ("?after=not-a-run", StatusCode::NOT_FOUND, "run_not_found"),
    ] {
        let (received, problem) = read(&local, query).await;
        assert_eq!(received, status, "{query}: {problem}");
        assert_eq!(problem["code"], code, "{query}");
    }
    assert!(routes.lock().assert_value().is_empty());
    let after = uuid::Uuid::now_v7().to_string();
    let (status, list) = read(&local, &format!("?after={after}")).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list, empty);
    assert_eq!(
        *routes.lock().assert_value(),
        [format!("list?after={after}")]
    );
}

#[tokio::test]
async fn a_remote_run_list_is_refused_past_the_page_size_or_with_an_invalid_row() {
    let fixture = Fixture::new().await;
    fixture.start(1).await;
    let remote = proxied(fixture).await;
    let (_, list) = read(&remote.proxy, "").await;
    let row = list["runs"][0].clone();
    assert_eq!(row["historyAvailable"], true, "{list}");
    let without_history = json!({"runId":row["runId"],"historyAvailable":false});
    let page = |rows: usize| json!({"runs":vec![without_history.clone(); rows],"nextCursor":null});
    let (status, full) = listed(&page(RUN_HISTORY_LIST_PAGE_SIZE)).await;
    assert_eq!(status, StatusCode::OK, "{full}");
    assert_eq!(
        full["runs"].as_array().assert_value().len(),
        RUN_HISTORY_LIST_PAGE_SIZE
    );
    let mut invalid = vec![
        page(RUN_HISTORY_LIST_PAGE_SIZE + 1),
        json!({"runs":{"first":row.clone()},"nextCursor":null}),
        json!({"nextCursor":null}),
    ];
    for (field, value) in [
        ("/historyRevision", json!(0)),
        ("/cursor", json!("not-a-position")),
    ] {
        let mut changed = row.clone();
        *changed.pointer_mut(field).assert_value() = value;
        invalid.push(json!({"runs":[changed],"nextCursor":null}));
    }
    for field in ["currentPartId", "ledgerRanges"] {
        let mut changed = row.clone();
        changed[field] = json!("retired-selector");
        invalid.push(json!({"runs":[changed],"nextCursor":null}));
    }
    for list in invalid {
        let (status, problem) = listed(&list).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{list}");
        assert_eq!(problem["code"], "history_incompatible", "{list}");
    }
}

#[tokio::test]
async fn a_remote_problem_reaches_the_list_the_run_its_history_and_its_feed_unchanged() {
    let id = uuid::Uuid::now_v7().to_string();
    let problem = openengine_cluster_protocol::TargetHttpProblem::new(
        "history_pending",
        "History is still being prepared.",
        None,
    )
    .assert_value();
    let routes = Arc::new(Mutex::new(Vec::new()));
    let local = fixed(FixedTransport {
        status: StatusCode::SERVICE_UNAVAILABLE.as_u16(),
        body: Arc::new(serde_json::to_vec(&problem).assert_value()),
        routes: routes.clone(),
    })
    .await;
    for (path, route) in [
        (String::new(), "list".to_owned()),
        (format!("/{id}"), format!("detail:{id}")),
        (format!("/{id}/history"), format!("timeline:{id}?after=")),
        (format!("/{id}/events"), format!("timeline:{id}?after=")),
    ] {
        let (status, received) = read(&local, &path).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert_eq!(received, json!(problem), "{path}");
        assert_eq!(
            std::mem::take(&mut *routes.lock().assert_value()),
            [route],
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_remote_run_refuses_positions_parts_and_ids_it_cannot_serve_without_asking() {
    let transport = fixed_transport(&json!({}));
    let routes = transport.routes.clone();
    let local = fixed(transport).await;
    let id = uuid::Uuid::now_v7().to_string();
    let malformed = (StatusCode::BAD_REQUEST, "invalid_cursor");
    let unknown = (StatusCode::NOT_FOUND, "run_not_found");
    let cases = [
        // A definition has no position.
        (format!("/{id}?after=v2:0"), malformed),
        (format!("/{id}?unknown=value"), malformed),
        ("/not-a-run".to_owned(), unknown),
        // Timeline pages and the live feed address the whole run, never one part of it.
        (format!("/{id}/history?partId={id}"), malformed),
        (format!("/{id}/history?unknown=value"), malformed),
        ("/not-a-run/history".to_owned(), unknown),
        (format!("/{id}/events?partId={id}"), malformed),
        (format!("/{id}/events?unknown=value"), malformed),
        ("/not-a-run/events".to_owned(), unknown),
    ];
    for (path, (status, code)) in cases {
        let (received, problem) = read(&local, &path).await;
        assert_eq!(received, status, "{path}: {problem}");
        assert_eq!(problem["code"], code, "{path}");
    }
    let twice = ui_get(
        &reqwest::Client::new(),
        &local,
        &format!("/ui/api/runs/{id}/events"),
    )
    .header("last-event-id", "v2:1")
    .header("last-event-id", "v2:2")
    .send()
    .await
    .assert_value();
    assert_eq!(twice.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        twice.json::<Value>().await.assert_value()["code"],
        "invalid_cursor"
    );
    assert!(routes.lock().assert_value().is_empty());
}

#[tokio::test]
async fn a_remote_definition_is_selected_by_logical_position_without_private_aliases() {
    let (fixture, middle, current) = rewound().await;
    let root = fixture.id.clone();
    let remote = proxied(fixture).await;
    let (status, run) = read(&remote.proxy, &format!("/{root}", root = root.as_str())).await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["runId"], root.as_str());
    assert_eq!(run["phase"], "finished");
    for key in [
        "parts",
        "partId",
        "currentPartId",
        "partView",
        "ledgerRanges",
    ] {
        assert!(run.get(key).is_none(), "{key}");
    }
    let position =
        crate::native_v2_observability::lineage::run_position(&root, &root, &initial_cursor());
    let (status, original) = read(
        &remote.proxy,
        &format!(
            "/{root}?at={position}",
            position = position.as_str(),
            root = root.as_str()
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{original}");
    assert_eq!(original["runId"], root.as_str());
    assert_eq!(original["definitionPosition"], position.as_str());
    for id in [&root, &middle, &current] {
        let (status, _) = read(
            &remote.proxy,
            &format!(
                "/{root}?partId={id}",
                id = id.as_str(),
                root = root.as_str()
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    for id in [&middle, &current] {
        let (status, _) = read(&remote.proxy, &format!("/{id}", id = id.as_str())).await;
        assert!(!status.is_success(), "private alias {id:?}");
    }
    assert_eq!(*remote.platform.part_reads.lock().assert_value(), [root]);
}

#[tokio::test]
async fn a_remote_definition_refuses_unavailable_and_foreign_position_results() {
    let (fixture, _, current) = rewound().await;
    let root = fixture.id.clone();
    let remote = proxied(fixture).await;
    let position =
        crate::native_v2_observability::lineage::run_position(&root, &root, &initial_cursor());
    let path = format!(
        "/{root}?at={position}",
        position = position.as_str(),
        root = root.as_str()
    );
    let (_, mut other, _) = samples().await;
    other["runId"] = json!(current);
    for (reply, status, code) in [
        (
            (
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"code":"history_pending","message":"Preparing history."}),
            ),
            StatusCode::SERVICE_UNAVAILABLE,
            "history_pending",
        ),
        (
            (StatusCode::OK, other),
            StatusCode::BAD_GATEWAY,
            "history_incompatible",
        ),
    ] {
        *remote.platform.part_reply.lock().assert_value() = Some(reply);
        let (received, problem) = read(&remote.proxy, &path).await;
        assert_eq!(received, status, "{problem}");
        assert_eq!(problem["code"], code);
    }
    assert_eq!(
        *remote.platform.part_reads.lock().assert_value(),
        [root.clone(), root]
    );
}
