//! The live feed of a remote run: one timeline page per event, a definition read before each
//! further page, and an end as soon as the run's history revision changes.
use super::*;

/// Answers a feed's reads in order and records which kind of read each one was, and when.
struct Replies {
    replies: Mutex<VecDeque<(StatusCode, Value)>>,
    asked: Mutex<Vec<(&'static str, tokio::time::Instant)>>,
}

#[async_trait::async_trait]
impl RunHistoryTransport for Replies {
    async fn canonical(&self) -> Result<bool, RunHistoryTransportError> {
        Ok(true)
    }
    async fn get(
        &self,
        request: RunHistoryRequest,
    ) -> Result<RunHistoryResponse, RunHistoryTransportError> {
        let kind = match request {
            RunHistoryRequest::TimelinePage { .. } => "page",
            RunHistoryRequest::Detail { .. } => "definition",
            _ => "other",
        };
        let read = (kind, tokio::time::Instant::now());
        self.asked.lock().assert_value().push(read);
        let (status, body) = self
            .replies
            .lock()
            .assert_value()
            .pop_front()
            .assert_value();
        RunHistoryResponse::new(status.as_u16(), serde_json::to_vec(&body).assert_value())
    }
}

fn ok(value: &Value) -> (StatusCode, Value) {
    (StatusCode::OK, value.clone())
}

fn problem(status: StatusCode, code: &str) -> (StatusCode, Value) {
    (status, json!({"code":code,"message":"Scripted problem."}))
}

/// The same record after a rewind raised the run's history revision.
fn rewound_copy(value: &Value) -> Value {
    let mut value = value.clone();
    value["historyRevision"] = json!(2);
    value
}

/// The page a poll reads at the head of `samples`: nothing new after the first page.
async fn head_page(fixture: &Fixture, first: &Value) -> Value {
    let ledger = fixture.service.open(&fixture.id).await.assert_value();
    let after = ledger
        .get(&fixture.id)
        .await
        .assert_value()
        .assert_value()
        .snapshot
        .cursor;
    assert_eq!(
        first["nextCursor"],
        crate::native_v2_observability::lineage::run_position(&fixture.id, &fixture.id, &after)
            .as_str()
    );
    let timeline = RunHistoryTimeline {
        revision: PositiveInteger::new(1).assert_value(),
        ranges: vec![SurvivingLedgerRange {
            part_id: fixture.id.clone(),
            after_cursor: initial_cursor(),
            through_cursor: after.clone(),
        }],
    };
    let page = fixture
        .service
        .page(&fixture.id, Some(after.clone()))
        .await
        .assert_value();
    timeline
        .page(
            TimelinePageRequest {
                run_id: &fixture.id,
                current_part: &fixture.id,
                offset: (0, after),
                head: None,
            },
            serde_json::from_value(page).assert_value(),
        )
        .assert_value()
}

/// Follows the run until the feed closes. Returns its frames and the reads behind them.
async fn follow(id: &RunId, replies: Vec<(StatusCode, Value)>) -> (String, Vec<&'static str>) {
    let transport = Arc::new(Replies {
        replies: Mutex::new(replies.into()),
        asked: Mutex::new(Vec::new()),
    });
    let local = local_server_with_runs(NativeRunHistory::transported(transport.clone())).await;
    let response = history_stream(&reqwest::Client::new(), &local.origin, id).await;
    let frames = tokio::time::timeout(Duration::from_secs(5), response.text())
        .await
        .assert_value()
        .assert_value();
    let asked = transport.asked.lock().assert_value().clone();
    (frames, asked.into_iter().map(|(kind, _)| kind).collect())
}

fn assert_ends_with_revision_two(frames: &str) {
    assert_eq!(frames.matches("event: history\n").count(), 1, "{frames}");
    assert_eq!(
        frames.matches("event: history_revision\n").count(),
        1,
        "{frames}"
    );
    assert!(frames.contains("\"historyRevision\":2"), "{frames}");
    assert!(!frames.contains("event: history_error"), "{frames}");
}

#[tokio::test]
async fn a_rewind_found_on_the_definition_or_on_the_next_page_ends_the_feed_with_the_revision() {
    let (fixture, definition, page) = samples().await;
    let later = head_page(&fixture, &page).await;
    for (replies, reads) in [
        (
            vec![ok(&page), ok(&rewound_copy(&definition))],
            vec!["page", "definition"],
        ),
        // The rewind committed after the definition was read.
        (
            vec![ok(&page), ok(&definition), ok(&rewound_copy(&later))],
            vec!["page", "definition", "page"],
        ),
    ] {
        let (frames, asked) = follow(&fixture.id, replies).await;
        assert_eq!(asked, reads);
        assert_ends_with_revision_two(&frames);
    }
}

#[tokio::test]
async fn a_page_that_fails_after_a_rewind_reports_the_rewind_and_otherwise_its_own_problem() {
    let (fixture, definition, page) = samples().await;
    let cut_away = problem(StatusCode::BAD_REQUEST, "invalid_cursor");
    let reads = ["page", "definition", "page", "definition"];

    // The position was cut away by a rewind that committed after the definition was read.
    let replies = vec![
        ok(&page),
        ok(&definition),
        cut_away.clone(),
        ok(&rewound_copy(&definition)),
    ];
    let (frames, asked) = follow(&fixture.id, replies).await;
    assert_eq!(asked, reads);
    assert_ends_with_revision_two(&frames);

    // The history is unchanged, so the page's own problem is the one to report.
    let replies = vec![
        ok(&page),
        ok(&definition),
        cut_away.clone(),
        ok(&definition),
    ];
    let (frames, asked) = follow(&fixture.id, replies).await;
    assert_eq!(asked, reads);
    assert_eq!(
        frames.matches("event: history_error\n").count(),
        1,
        "{frames}"
    );
    assert!(frames.contains("\"code\":\"invalid_cursor\""), "{frames}");
    assert!(!frames.contains("event: history_revision"), "{frames}");

    // The run can no longer be read at all: that outranks the stale position.
    let replies = vec![
        ok(&page),
        ok(&definition),
        cut_away,
        problem(StatusCode::NOT_FOUND, "run_not_found"),
    ];
    let (frames, asked) = follow(&fixture.id, replies).await;
    assert_eq!(asked, reads);
    assert!(frames.contains("\"code\":\"run_not_found\""), "{frames}");
    assert!(!frames.contains("invalid_cursor"), "{frames}");
}

#[tokio::test]
async fn a_definition_that_cannot_be_read_ends_the_feed_with_its_problem() {
    let (fixture, _, page) = samples().await;
    let replies = vec![ok(&page), problem(StatusCode::NOT_FOUND, "run_not_found")];
    let (frames, asked) = follow(&fixture.id, replies).await;
    assert_eq!(asked, ["page", "definition"]);
    assert_eq!(frames.matches("event: history\n").count(), 1, "{frames}");
    assert_eq!(
        frames.matches("event: history_error\n").count(),
        1,
        "{frames}"
    );
    assert!(frames.contains("\"code\":\"run_not_found\""), "{frames}");
}

#[tokio::test]
async fn a_finished_remote_run_is_replayed_page_by_page_and_the_feed_closes_at_its_end() {
    let fixture = Fixture::new().await;
    fixture.start(1).await;
    let mut events = safe_logs(MAX_REPLAY_EVENTS + 12, "remote line");
    events.extend([live::completed(&fixture, 1), live::terminal()]);
    fixture
        .ledger
        .append(&fixture.id, events)
        .await
        .assert_value();
    let id = fixture.id.clone();
    let remote = proxied(fixture).await;
    let response = history_stream(&reqwest::Client::new(), &remote.proxy.origin, &id).await;
    // Only a page that is finished, complete and fully observed closes the feed by itself.
    let frames = tokio::time::timeout(Duration::from_secs(5), response.text())
        .await
        .assert_value()
        .assert_value();
    let ids = frames
        .lines()
        .filter_map(|line| line.strip_prefix("id: "))
        .collect::<Vec<_>>();
    let head = MAX_REPLAY_EVENTS + 16;
    assert_eq!(
        ids,
        [
            super::super::super::lineage::position(&id, &id, MAX_REPLAY_EVENTS as u64),
            super::super::super::lineage::position(&id, &id, head as u64),
        ]
    );
    assert_eq!(frames.matches("event: history\n").count(), 2);
    assert!(!frames.contains("event: history_error"));
    assert!(!frames.contains("event: history_revision"));
}

#[tokio::test]
async fn a_rewind_between_polls_ends_a_live_remote_feed_with_the_new_history_revision() {
    let (fixture, middle, prior, cut) = rewind_fixture().await;
    let root = fixture.id.clone();
    let remote = proxied(fixture).await;
    let (_, before) = read(&remote.proxy, &format!("/{}", root.as_str())).await;
    assert_eq!(before["historyRevision"], 1, "{before}");
    assert!(before.get("parts").is_none());
    assert!(!before.to_string().contains(middle.as_str()));
    let mut response = history_stream(&reqwest::Client::new(), &remote.proxy.origin, &root).await;
    let first = response.chunk().await.assert_value().assert_value();
    assert!(String::from_utf8_lossy(&first).contains("event: history\n"));
    let current = {
        let _turn = remote.platform.turn.lock().await;
        rewind(&remote.fixture, &middle, &prior, &cut).await
    };
    let rest = tokio::time::timeout(Duration::from_secs(5), response.text())
        .await
        .assert_value()
        .assert_value();
    assert_eq!(
        rest.matches("event: history_revision\n").count(),
        1,
        "{rest}"
    );
    assert!(rest.contains("\"historyRevision\":2"), "{rest}");
    assert!(!rest.contains("event: history_error"), "{rest}");
    // The closed feed's run opens again on the parts that survived.
    let (status, after) = read(&remote.proxy, &format!("/{}", root.as_str())).await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["historyRevision"], 2);
    assert!(after.get("parts").is_none());
    assert!(!after.to_string().contains(current.as_str()));
}

/// Everything the feed sends within `window`.
async fn frames_within(response: &mut reqwest::Response, window: Duration) -> String {
    let mut frames = String::new();
    let _ = tokio::time::timeout(window, async {
        while let Some(chunk) = response.chunk().await.assert_value() {
            frames.push_str(&String::from_utf8_lossy(&chunk));
        }
    })
    .await;
    frames
}

#[tokio::test]
async fn an_unchanged_remote_run_is_not_sent_again_and_a_later_change_still_arrives() {
    let fixture = Fixture::new().await;
    fixture.start(1).await;
    let id = fixture.id.clone();
    let remote = proxied(fixture).await;
    let mut response = history_stream(&reqwest::Client::new(), &remote.proxy.origin, &id).await;
    // The first page, and the first poll after it. Every later poll finds the same run, however
    // many of them fit into the window.
    let idle = frames_within(&mut response, Duration::from_millis(1_800)).await;
    let sent = idle.matches("event: history\n").count();
    assert!((1..=2).contains(&sent), "{sent} events: {idle}");

    remote
        .fixture
        .ledger
        .append(&id, safe_logs(1, "later line"))
        .await
        .assert_value();
    // The wait between polls has grown meanwhile, at most to the remote maximum.
    let changed = tokio::time::timeout(Duration::from_secs(12), async {
        let mut frames = String::new();
        while !frames.contains("later line 0") {
            let chunk = response.chunk().await.assert_value().assert_value();
            frames.push_str(&String::from_utf8_lossy(&chunk));
        }
        frames
    })
    .await
    .assert_value();
    let all = format!("{idle}{changed}");
    assert!(all.matches("event: history\n").count() <= 3, "{all}");
    assert!(!all.contains("event: history_error"), "{all}");
    assert!(!all.contains("event: history_revision"), "{all}");
}

#[tokio::test]
async fn an_unchanged_remote_run_is_polled_at_a_doubling_wait_until_a_change_resets_it() {
    let (fixture, definition, page) = samples().await;
    let unchanged = head_page(&fixture, &page).await;
    let mut suspending = definition.clone();
    suspending["suspendRequested"] = json!(true);
    let polls = |definition: &Value, times| vec![[ok(definition), ok(&unchanged)]; times].concat();
    let replies = [
        vec![ok(&page)],
        // Sent once, then found unchanged four times.
        polls(&definition, 5),
        // The definition changed: sent once more, then found unchanged once.
        polls(&suspending, 2),
        vec![ok(&rewound_copy(&suspending))],
    ]
    .concat();
    let transport = Arc::new(Replies {
        replies: Mutex::new(replies.into()),
        asked: Mutex::new(Vec::new()),
    });
    let query = crate::profile_ui::runs::lineage::BrowserQuery {
        at: None,
        after: None,
    };
    let request = (
        fixture.id.as_str().to_owned(),
        Ok(Query(query)),
        HeaderMap::new(),
    );
    drop(fixture);
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let response = crate::profile_ui::runs::canonical::events(
        RemoteRunHistory::new(transport.clone()),
        request,
        crate::profile_ui::server::Shutdown::default(),
    )
    .await
    .assert_value();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .assert_value();
    let frames = String::from_utf8_lossy(&body);
    assert_eq!(frames.matches("event: history\n").count(), 3, "{frames}");
    assert!(frames.contains("event: history_revision\n"), "{frames}");
    let polled = transport
        .asked
        .lock()
        .assert_value()
        .iter()
        .filter(|(kind, _)| *kind == "definition")
        // The paused clock wakes each sleep a millisecond late.
        .map(|(_, at)| at.duration_since(started).as_millis() / 100 * 100)
        .collect::<Vec<_>>();
    // Half a second after each page sent, then twice the wait each time up to four seconds.
    assert_eq!(
        polled,
        [500, 1_000, 2_000, 4_000, 8_000, 12_000, 12_500, 13_500]
    );
}
