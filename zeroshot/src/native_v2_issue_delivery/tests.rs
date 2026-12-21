use super::*;
use super::store::IssuePublication;
use crate::source_code_provider::adapters::core::http_fixture::Json;
use openengine_cluster_protocol::{
    NodeName, WorkerRef, SourceForgeProviderId, SourceRepositoryId, SourceForgeBaseUrl,
};
use crate::native_v2_contract::{ExecutionId, ExecutionRef, NodeInstanceId};
use crate::native_v2_runner::{NodeRole, NodeResponseContract};
use crate::source_code_provider::adapters::core::http_fixture::{self, IntoResponse};
use reqwest::StatusCode;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
const REPO: &str = "https://forge.example/prefix/acme/project";
fn forge(provider: &str) -> SourceForgeIdentity {
    SourceForgeIdentity {
        provider: SourceForgeProviderId::new(provider).unwrap(),
        repository: SourceRepositoryId::new("acme/project").unwrap(),
        base_url: Some(SourceForgeBaseUrl::new("https://forge.example/prefix").unwrap()),
    }
}
fn binding() -> NodeRuntimeBinding {
    serde_json::from_value(json!({"kind":"issue_delivery"})).unwrap()
}
#[derive(Default)]
struct Store {
    values: StdMutex<BTreeMap<String, IssuePublication>>,
    fail: AtomicBool,
}
#[async_trait]
impl IssuePublicationStore for Store {
    async fn load(&self, key: &str) -> Result<Option<IssuePublication>, String> {
        Ok(self.values.lock().unwrap().get(key).cloned())
    }
    async fn compare_and_set(
        &self,
        key: &str,
        expected: Option<&IssuePublication>,
        next: Option<&IssuePublication>,
    ) -> Result<(), String> {
        let mut records = self.values.lock().unwrap();
        if records.get(key) != expected {
            return Err("concurrent publication".into());
        }
        if matches!(next, Some(IssuePublication::Confirmed(_)))
            && self.fail.swap(false, Ordering::SeqCst)
        {
            return Err("interrupted before confirmation".into());
        }
        match next {
            Some(record) => records.insert(key.into(), record.clone()),
            None => records.remove(key),
        };
        Ok(())
    }
}
fn adapter(provider: &str, store: Arc<dyn IssuePublicationStore>) -> IssueDeliveryAdapter {
    let forge = forge(provider);
    let api = IssueApi::new(&forge, ForgeNetwork::default()).unwrap();
    IssueDeliveryAdapter {
        lineage: openengine_cluster_protocol::RunId::new("test-run"),
        forge,
        api,
        store,
        serial: Arc::new(Mutex::new(None)),
    }
}
async fn serve_supported(
    listener: tokio::net::TcpListener,
    provider: &'static str,
    handler: impl Fn(http_fixture::Request) -> http_fixture::Response + Send + Sync + 'static,
) {
    let (path, version) = match provider {
        "source.github" => ("/meta", json!({"installed_version":"3.22.2"})),
        "source.gitlab" => ("/version", json!({"version":"19.5.1-ee"})),
        _ => ("/version", json!({"version":"17.0.2"})),
    };
    http_fixture::serve(listener, move |request| {
        if request.method == Method::GET && request.uri.path().ends_with(path) {
            Json(version.clone()).into_response()
        } else if request.method == Method::GET
            && provider != "source.gitlab"
            && let Some((_, number)) = request.uri.path().rsplit_once("/issues/")
            && let Ok(number) = number.parse::<u64>()
        {
            Json(json!({"number":number, "labels":[{"name":"bug"}]})).into_response()
        } else {
            handler(request)
        }
    })
    .await;
}
#[tokio::test]
async fn every_local_refusal_preflights_the_complete_list() {
    let adapter = adapter("source.github", Arc::new(Store::default()));
    let good = json!({"url":REPO,"title":"new"});
    let bad = vec![
        json!({}),
        json!({"url":REPO}),
        json!({"url":REPO,"title":"x","removeLabels":[]}),
        json!({"url":REPO,"title":"x","close":false}),
        json!({"url":format!("{REPO}/issues/1"),"labels":["same"],"removeLabels":["same"]}),
        json!({"url":format!("{REPO}/issues/1"),"extra":1}),
        json!({"url":format!("{REPO}/pull/1")}),
        json!({"url":"https://forge.example.evil/prefix/acme/project","title":"x"}),
        json!({"url":"https://forge.example/prefix/acme/other","title":"x"}),
        json!({"url":format!("{REPO}/issues/1"),"labels":vec!["x";101]}),
        json!({"url":format!("{REPO}/issues/1"),"removeLabels":vec!["x";101]}),
        json!({"url":format!("{REPO}/issues/1"),"comments":vec!["x";101]}),
    ];
    for bad in bad {
        let error = adapter
            .prepare(&json!({"issues":[good,bad]}), &binding(), None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("entry 2"), "{error}");
    }
    assert!(
        adapter
            .prepare(&json!({"issues":[]}), &binding(), None)
            .await
            .unwrap()
            .is_empty()
    );
    let nulls = json!({"url":format!("{REPO}/issues/1"),"title":null,"body":null,"labels":null,"removeLabels":null,"comments":null,"close":null});
    assert!(
        adapter
            .prepare(&json!({"issues":[nulls]}), &binding(), None)
            .await
            .is_ok()
    );
    let new = json!({"url":REPO,"title":"x".repeat(100_000),"body":"b".repeat(100_000),"labels":vec!["x";100],"comments":vec!["long text";100]});
    assert!(
        adapter
            .prepare(&json!({"issues":[new]}), &binding(), None)
            .await
            .is_ok()
    );
    let items = vec![json!({"url":format!("{REPO}/issues/1")}); 1000];
    let max: NodeRuntimeBinding =
        serde_json::from_value(json!({"kind":"issue_delivery","maxIssues":1000})).unwrap();
    assert_eq!(
        adapter
            .prepare(&json!({"issues":items}), &max, None)
            .await
            .unwrap()
            .len(),
        1000
    );
    assert!(
        adapter
            .prepare(&json!({"issues":vec![good;11]}), &binding(), None)
            .await
            .is_err()
    );
    for n in [0, 1001] {
        assert!(
            serde_json::from_value::<NodeRuntimeBinding>(
                json!({"kind":"issue_delivery","maxIssues":n})
            )
            .is_err()
        );
    }
}
#[test]
fn url_grammar_is_bound_to_the_exact_source_instance() {
    for provider in ["source.github", "source.forgejo", "source.gitlab"] {
        let forge = forge(provider);
        let issue = if provider == "source.gitlab" {
            format!("{REPO}/-/issues/123")
        } else {
            format!("{REPO}/issues/123")
        };
        assert_eq!(
            classify(&format!("{issue}?q=1#comment-9"), &forge)
                .unwrap()
                .issue,
            Some(123)
        );
        assert!(classify(REPO, &forge).unwrap().issue.is_none());
        for bad in [
            REPO.replace("https:", "http:"),
            REPO.replace("forge.example", "forge.example.attacker"),
            REPO.replace("/prefix/", "/prefix-evil/"),
            format!("{REPO}/-/merge_requests/1"),
            format!(
                "{REPO}/{}/1",
                if provider == "source.gitlab" {
                    "-/pull"
                } else {
                    "pull"
                }
            ),
            format!(
                "{REPO}/{}/0",
                if provider == "source.gitlab" {
                    "-/issues"
                } else {
                    "issues"
                }
            ),
            format!(
                "{REPO}/{}/1/files",
                if provider == "source.gitlab" {
                    "-/issues"
                } else {
                    "issues"
                }
            ),
            REPO.replace("acme", "a%2fcm"),
            REPO.replace("https://", "https://user@"),
            REPO.replace("forge.example", "forge.example:444"),
        ] {
            assert!(classify(&bad, &forge).is_err(), "{provider}: {bad}");
        }
    }
    assert_eq!(
        classify(
            "https://forge.example/prefix/group/sub/project/-/issues/17",
            &forge("source.gitlab")
        )
        .unwrap()
        .repository,
        "group/sub/project"
    );
}
#[tokio::test]
async fn gitlab_repository_names_are_not_issue_or_merge_request_routes() {
    let mut adapter = adapter("source.gitlab", Arc::new(Store::default()));
    for repository in [
        "acme/issues",
        "issues/project",
        "acme/pull",
        "acme/merge_requests",
        "acme/commit",
        "engineering/issues/project",
        "engineering/commit/project",
        "engineering/tree/project",
        "engineering/blob/project",
    ] {
        adapter.forge.repository = SourceRepositoryId::new(repository).unwrap();
        let url = format!("https://forge.example/prefix/{repository}");
        assert_eq!(
            classify(&url, &adapter.forge).unwrap().repository,
            repository
        );
        let issue = format!("{url}/-/issues/17?query=1#note-9");
        assert_eq!(classify(&issue, &adapter.forge).unwrap().issue, Some(17));
        for destinations in [None, Some(vec![url.clone()])] {
            let mut binding = binding();
            if let NodeRuntimeBinding::IssueDelivery {
                destinations: allowed,
                ..
            } = &mut binding
            {
                *allowed = destinations;
            }
            adapter
                .prepare(
                    &json!({"issues":[{"url":url,"title":"new"},{"url":issue}]}),
                    &binding,
                    None,
                )
                .await
                .unwrap();
        }
        for route in [
            "-/merge_requests/1",
            "-/issues/0",
            "-/issues/1/files",
            "-/tree/main",
        ] {
            assert!(classify(&format!("{url}/{route}"), &adapter.forge).is_err());
        }
    }
}
async fn invocation(adapter: &IssueDeliveryAdapter, input: Value) -> DriverInvocation {
    let binding:NodeRuntimeBinding=serde_json::from_value(json!({"kind":"issue_delivery","connections":{"forge":[adapter.api.credential_field().unwrap()]}})).unwrap();
    let environment = ResolvedEnvironment::exact(
        &binding,
        BTreeMap::from([(
            EnvironmentVariableName::new(adapter.api.credential_field().unwrap()).unwrap(),
            "fixture-token".to_owned(),
        )]),
    )
    .unwrap();
    let node = NodeInvocation {
        reference: ExecutionRef {
            origin_run_id: None,
            public_run_id: None,
            run_id: openengine_cluster_protocol::RunId::new("run"),
            node: NodeName::new("issues").unwrap(),
            node_instance: NodeInstanceId::new(1).unwrap(),
            execution: ExecutionId::new(1).unwrap(),
        },
        worker: WorkerRef::new(ISSUE_DELIVERY_WORKER_REF).unwrap(),
        instructions: None,
        input,
        binding,
    };
    let session = adapter.open(&node, &environment).await.unwrap();
    DriverInvocation {
        file_roots: Vec::new(),
        dispatch: Default::default(),
        host_context: None,
        node,
        role: NodeRole::Verifier,
        response: NodeResponseContract::Verifier {
            output: issue_result_schema().unwrap(),
            signals: BTreeMap::new(),
            diagnostic: openengine_cluster_protocol::PayloadType::Null,
        },
        environment,
        session,
        provider_session_slot: NodeInstanceId::new(1).unwrap(),
        provider_home_slot: NodeInstanceId::new(1).unwrap(),
        auxiliary: false,
    }
}
async fn run(
    adapter: &IssueDeliveryAdapter,
    input: Value,
) -> Result<WorkerOutcome, NodeRunnerError> {
    let (_cancel, control, _durable) =
        crate::native_v2_runner::test_support::control_with_capacity(4096);
    adapter.run(invocation(adapter, input).await, control).await
}
type Calls = Arc<StdMutex<Vec<(Method, String, Value)>>>;
struct Fixture {
    adapter: IssueDeliveryAdapter,
    calls: Calls,
    task: tokio::task::JoinHandle<()>,
    status: Arc<AtomicUsize>,
    message: Arc<StdMutex<String>>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn fixture(provider: &'static str, store: Arc<dyn IssuePublicationStore>) -> Fixture {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let calls = Calls::default();
    let retained = calls.clone();
    let counter = AtomicUsize::new(10);
    let status = Arc::new(AtomicUsize::new(0));
    let errors = status.clone();
    let message = Arc::new(StdMutex::new("fixture refusal".to_owned()));
    let refusal = message.clone();
    let gitlab = provider == "source.gitlab";
    let task = tokio::spawn(serve_supported(listener, provider, move |request| {
        let body = if request.body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&request.body).unwrap()
        };
        let path = request.uri.path().to_owned();
        assert_eq!(request.headers["authorization"], "Bearer fixture-token");
        retained
            .lock()
            .unwrap()
            .push((request.method.clone(), path.clone(), body));
        let status = errors.load(Ordering::SeqCst);
        if status > 0 && path.contains("/issues/9/") {
            return (
                StatusCode::from_u16(status as u16).unwrap(),
                Json(json!({"message":if status==403{if gitlab {"403 Forbidden".into()} else {"Issue is locked".into()}}else{refusal.lock().unwrap().clone()}})),
            )
                .into_response();
        }
        if request.method == Method::GET && path.ends_with("/labels") {
            return Json(json!([{"id":41,"name":"bug"},{"id":42,"name":"old"}])).into_response();
        }
        if request.method == Method::DELETE {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"message":"label absent"})),
            )
                .into_response();
        }
        if request.method == Method::POST && path.ends_with("/issues") {
            let number = counter.fetch_add(1, Ordering::SeqCst);
            return Json(json!({"number":number,"iid":number})).into_response();
        }
        Json(json!({"id":1,"state":"closed"})).into_response()
    }));
    let mut adapter = adapter(provider, store);
    adapter.api = adapter.api.with_test_endpoint(&origin);
    Fixture {
        adapter,
        calls,
        task,
        status,
        message,
    }
}
#[tokio::test]
async fn all_forges_create_comment_update_remove_and_close_in_order() {
    for provider in ["source.github", "source.gitlab", "source.forgejo"] {
        let fixture = fixture(provider, Arc::new(Store::default())).await;
        let issue = if provider == "source.gitlab" {
            format!("{REPO}/-/issues/2")
        } else {
            format!("{REPO}/issues/2")
        };
        let result=run(&fixture.adapter,json!({"issues":[{"url":REPO,"title":"new","body":"/close","labels":["bug"],"comments":["first","/assign"]},{"url":issue,"title":"edited title","body":"/assign","labels":["bug"],"removeLabels":["old","absent"],"comments":["last"],"close":true}]})).await.unwrap();
        let WorkerOutcome::Verifier { output, .. } = result else {
            panic!()
        };
        assert_eq!(output["issues"].as_array().unwrap().len(), 2);
        let calls = fixture.calls.lock().unwrap();
        let create = calls
            .iter()
            .find(|(m, p, _)| *m == Method::POST && p.ends_with("/issues"))
            .unwrap();
        match provider {
            "source.github" => assert_eq!(create.2["labels"], json!(["bug"])),
            "source.gitlab" => {
                assert_eq!(create.2["labels"], "bug");
                assert_eq!(create.2["description"], "\\/close");
                assert!(create.1.contains("acme%2Fproject"));
            }
            _ => {
                assert_eq!(create.2["labels"], json!([41]));
                assert_eq!(
                    calls
                        .iter()
                        .filter(|(m, p, _)| *m == Method::GET && p.ends_with("/labels"))
                        .count(),
                    1
                );
            }
        }
        let comments: Vec<_> = calls
            .iter()
            .filter_map(|(_, p, b)| {
                (p.ends_with("/comments") || p.ends_with("/notes")).then_some(b["body"].clone())
            })
            .collect();
        assert_eq!(
            comments,
            json!([
                "first",
                if provider == "source.gitlab" {
                    "\\/assign"
                } else {
                    "/assign"
                },
                "last"
            ])
            .as_array()
            .unwrap()
            .clone()
        );
        assert!(
            calls
                .last()
                .unwrap()
                .2
                .get(if provider == "source.gitlab" {
                    "state_event"
                } else {
                    "state"
                })
                .is_some()
        );
        let updates: Vec<_> = calls
            .iter()
            .filter(|(_, path, _)| path.contains("/issues/2"))
            .map(|(method, path, body)| {
                (
                    method.as_str(),
                    path.split("/issues/2").nth(1).unwrap(),
                    body.clone(),
                )
            })
            .collect();
        let expected = match provider {
            "source.gitlab" => vec![
                (
                    "PUT",
                    "",
                    json!({"title":"edited title","description":"\\/assign"}),
                ),
                ("PUT", "", json!({"add_labels":"bug"})),
                ("PUT", "", json!({"remove_labels":"old,absent"})),
                ("POST", "/notes", json!({"body":"last"})),
                ("PUT", "", json!({"state_event":"close"})),
            ],
            "source.forgejo" => vec![
                (
                    "PATCH",
                    "",
                    json!({"title":"edited title","body":"/assign"}),
                ),
                ("POST", "/labels", json!({"labels":[41]})),
                ("DELETE", "/labels/42", Value::Null),
                ("POST", "/comments", json!({"body":"last"})),
                ("PATCH", "", json!({"state":"closed"})),
            ],
            _ => vec![
                (
                    "PATCH",
                    "",
                    json!({"title":"edited title","body":"/assign"}),
                ),
                ("POST", "/labels", json!({"labels":["bug"]})),
                ("DELETE", "/labels/old", Value::Null),
                ("DELETE", "/labels/absent", Value::Null),
                ("POST", "/comments", json!({"body":"last"})),
                ("PATCH", "", json!({"state":"closed"})),
            ],
        };
        assert_eq!(updates, expected, "{provider}");
    }
}
#[tokio::test]
async fn repeats_extra_comments_and_parallel_invocations_do_not_duplicate_confirmed_writes() {
    let fixture = fixture("source.github", Arc::new(Store::default())).await;
    let input = json!({"issues":[{"url":REPO,"title":"once","comments":["same","same"]}]});
    let (a, b) = tokio::join!(
        run(&fixture.adapter, input.clone()),
        run(&fixture.adapter, input)
    );
    assert!(a.is_ok() && b.is_ok());
    assert_eq!(a.unwrap(), b.unwrap());
    run(
        &fixture.adapter,
        json!({"issues":[{"url":REPO,"title":"once","comments":["same","same","added"]}]}),
    )
    .await
    .unwrap();
    let calls = fixture.calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .filter(|(_, p, _)| p.ends_with("/issues"))
            .count(),
        1
    );
    assert_eq!(calls.len(), 4);
}
#[tokio::test]
async fn unconfirmed_create_is_not_resent_and_local_records_survive_reopening() {
    let store = Arc::new(Store::default());
    store.fail.store(true, Ordering::SeqCst);
    let fixture = fixture("source.gitlab", store).await;
    let input = json!({"issues":[{"url":REPO,"title":"retry"}]});
    assert!(run(&fixture.adapter, input.clone()).await.is_err());
    assert!(run(&fixture.adapter, input).await.is_err());
    assert_eq!(fixture.calls.lock().unwrap().len(), 1);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("records");
    let key = digest(&json!("key"));
    LocalIssuePublicationStore::new(root.clone())
        .compare_and_set(
            &key,
            None,
            Some(&IssuePublication::Confirmed(
                "https://forge.example/prefix/acme/project/issues/1".into(),
            )),
        )
        .await
        .unwrap();
    assert!(
        LocalIssuePublicationStore::new(root)
            .load(&key)
            .await
            .unwrap()
            .is_some()
    );
}
#[tokio::test]
async fn entry_errors_continue_but_unusable_forges_stop_and_resume_unrecorded_work() {
    for provider in ["source.github", "source.gitlab", "source.forgejo"] {
        for status in [404, 410, 422, 403, 401, 429, 500] {
            let fixture = fixture(provider, Arc::new(Store::default())).await;
            fixture.status.store(status, Ordering::SeqCst);
            let issue = if provider == "source.gitlab" {
                format!("{REPO}/-/issues/9")
            } else {
                format!("{REPO}/issues/9")
            };
            let input = json!({"issues":[{"url":issue,"comments":["refused"]},{"url":REPO,"title":"following"}]});
            let error = run(&fixture.adapter, input.clone())
                .await
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("entry 1") && error.contains(&status.to_string()),
                "{error}"
            );
            let stopped = [401, 429, 500].contains(&status);
            assert_eq!(
                fixture.calls.lock().unwrap().len(),
                if stopped { 1 } else { 2 }
            );
            fixture.status.store(0, Ordering::SeqCst);
            if status == 500 {
                assert!(run(&fixture.adapter, input).await.is_err());
                assert_eq!(fixture.calls.lock().unwrap().len(), 1);
                continue;
            }
            run(&fixture.adapter, input).await.unwrap();
            assert_eq!(
                fixture
                    .calls
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(_, p, _)| p.ends_with("/issues"))
                    .count(),
                1
            );
        }
    }
}
#[tokio::test]
async fn unknown_forgejo_label_fails_entry_before_filing_and_other_destinations_work() {
    let fixture = fixture("source.forgejo", Arc::new(Store::default())).await;
    let error=run(&fixture.adapter,json!({"issues":[{"url":REPO,"title":"refuse","labels":["unknown"]},{"url":REPO,"title":"valid","labels":["bug"]}]})).await.unwrap_err();
    assert!(error.to_string().contains("unknown Forgejo label"));
    assert_eq!(fixture.calls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn invalid_later_entries_and_empty_input_never_contact_the_forge() {
    let fixture = fixture("source.gitlab", Arc::new(Store::default())).await;
    let valid = json!({"url":REPO,"title":"must not be written"});
    for invalid in [
        json!({"url":REPO}),
        json!({"url":REPO,"title":"x","extra":null}),
        json!({"url":REPO,"title":"x","comments":vec!["x";101]}),
    ] {
        assert!(
            run(&fixture.adapter, json!({"issues":[valid,invalid]}))
                .await
                .unwrap_err()
                .to_string()
                .contains("entry 2")
        );
    }
    let mut invocation = invocation(&fixture.adapter, json!({"issues":[]})).await;
    invocation.environment = ResolvedEnvironment::exact(&binding(), BTreeMap::new()).unwrap();
    let (_cancel, control, _durable) =
        crate::native_v2_runner::test_support::control_with_capacity(4096);
    assert_eq!(
        fixture.adapter.run(invocation, control).await.unwrap(),
        outcome(Vec::new())
    );
    assert!(fixture.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_comment_confirmation_keeps_the_reservation_and_refuses_a_duplicate_post() {
    let store = Arc::new(Store::default());
    store.fail.store(true, Ordering::SeqCst);
    let fixture = fixture("source.gitlab", store).await;
    let input = json!({"issues":[{"url":format!("{REPO}/-/issues/1"),"comments":["resend"]}]});
    assert!(run(&fixture.adapter, input.clone()).await.is_err());
    assert!(
        run(&fixture.adapter, input)
            .await
            .unwrap_err()
            .to_string()
            .contains("unconfirmed")
    );
    assert_eq!(fixture.calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn parallel_lists_hold_the_serial_lane_through_durable_confirmation() {
    #[derive(Default)]
    struct PausedStore {
        store: Store,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
        first: AtomicBool,
    }
    #[async_trait]
    impl IssuePublicationStore for PausedStore {
        async fn load(&self, key: &str) -> Result<Option<IssuePublication>, String> {
            self.store.load(key).await
        }
        async fn compare_and_set(
            &self,
            key: &str,
            expected: Option<&IssuePublication>,
            next: Option<&IssuePublication>,
        ) -> Result<(), String> {
            if expected.is_some() && !self.first.swap(true, Ordering::SeqCst) {
                self.entered.notify_one();
                self.release.notified().await;
            }
            self.store.compare_and_set(key, expected, next).await
        }
    }
    let store = Arc::new(PausedStore::default());
    let fixture = fixture("source.gitlab", store.clone()).await;
    let first = run(
        &fixture.adapter,
        json!({"issues":[{"url":REPO,"title":"one","comments":["one"]}]}),
    );
    let second = async {
        store.entered.notified().await;
        let request = run(
            &fixture.adapter,
            json!({"issues":[{"url":REPO,"title":"two","comments":["two"]}]}),
        );
        tokio::pin!(request);
        tokio::select! {result=&mut request=>panic!("second list escaped serialization: {result:?}"), _=tokio::time::sleep(Duration::from_millis(30))=>{}}
        assert_eq!(fixture.calls.lock().unwrap().len(), 1);
        store.release.notify_one();
        request.await.unwrap();
    };
    let (first, ()) = tokio::join!(first, second);
    first.unwrap();
    let calls = fixture.calls.lock().unwrap();
    assert!(calls[0].1.ends_with("/issues") && calls[1].1.ends_with("/notes"));
    assert!(calls[2].1.ends_with("/issues") && calls[3].1.ends_with("/notes"));
}

#[tokio::test]
async fn forgejo_labels_paginate_and_cache_each_repository_independently() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let reads = Arc::new(AtomicUsize::new(0));
    let captured = reads.clone();
    let task = tokio::spawn(serve_supported(
        listener,
        "source.forgejo",
        move |request| {
            let second = request.uri.path().contains("/other/");
            if request.method == Method::GET {
                captured.fetch_add(1, Ordering::SeqCst);
                if request
                    .uri
                    .query_pairs()
                    .any(|(k, v)| k == "page" && v == "1")
                {
                    return Json(json!([{"id":1,"name":"unrelated"}]))
                        .into_response()
                        .header("Link", "<https://untrusted.example/ignored>; rel=\"next\"");
                }
                return Json(json!([{"id":if second{52}else{42},"name":"bug"}])).into_response();
            }
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(body["labels"], json!([if second { 52 } else { 42 }]));
            Json(json!({"number":3})).into_response()
        },
    ));
    let mut adapter = adapter("source.forgejo", Arc::new(Store::default()));
    adapter.api = adapter.api.with_test_endpoint(&origin);
    let mut invocation=invocation(&adapter,json!({"issues":[{"url":REPO,"title":"one","labels":["bug"]},{"url":REPO,"title":"two","labels":["bug"]},{"url":"https://forge.example/prefix/acme/other","title":"three","labels":["bug"]}]})).await;
    if let NodeRuntimeBinding::IssueDelivery { destinations, .. } = &mut invocation.node.binding {
        *destinations = Some(vec![
            REPO.into(),
            "https://forge.example/prefix/acme/other".into(),
        ]);
    }
    let (_cancel, control, _durable) =
        crate::native_v2_runner::test_support::control_with_capacity(4096);
    adapter.run(invocation, control).await.unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    task.abort();
}

#[tokio::test]
async fn admitted_loop_and_map_execute_through_the_supervisor_without_repeats() {
    for mapped in [false, true] {
        let mut fixture = fixture("source.gitlab", Arc::new(Store::default())).await;
        let input = issue_input_schema().unwrap();
        let node = json!({"kind":"verifier","name":"issues","worker":ISSUE_DELIVERY_WORKER_REF,
            "input":input,"output":issue_result_schema().unwrap(),"signals":{},"diagnostic":{"kind":"null"},
            "inputBindings":[{"target":["issues"],"value":{"source":"state","path":["issues"]}}],"writeBindings":[],"attempts":1});
        let group = if mapped {
            json!({"kind":"map","name":"mapped","state":input,"body":node,"over":{"source":"state","path":["issues"]},"maxItems":2,"promotedStatePaths":[]})
        } else {
            json!({"kind":"loop","name":"looped","state":input,"body":node,"maxIterations":2,"promotedStatePaths":[]})
        };
        let entry = json!({"url":REPO,"title":"once","comments":["once"]});
        let submission=serde_json::from_value(json!({
            "title":"Issue loop/map","submissionKey":"issue-supervisor",
            "graph":{"profile":"openengine.graph.full/v1","initialInput":input,
                "policy":{"policy":"policy.native-v2@1","default":"deny"},
                "root":{"kind":"seq","name":"root","state":input,"children":[group,{"kind":"succeed","name":"done","output":{"kind":"null"},"bindings":[]}],"promotedStatePaths":[]}},
            "initialInput":{"issues":[entry,entry]},
            "runtime":{"harness":"codex","provider":"openai","size":"medium","workspaceCheckpoints":false,
                "nodes":{"issues":{"kind":"issue_delivery","connections":{"forge":["GITLAB_TOKEN"]}}}},
            "source":{"repository":"acme/project","branch":"main","revision":"0123456789abcdef0123456789abcdef01234567",
                "remote":{"url":"https://forge.example/prefix/acme/project.git","forge":forge("source.gitlab")}}
        })).unwrap();
        let (_, stored) = supervise_submission(&mut fixture, submission).await;
        assert_eq!(stored.snapshot.executions.len(), 2);
        assert_eq!(fixture.calls.lock().unwrap().len(), 2, "mapped={mapped}");
        fixture.task.abort();
    }
}

async fn supervise_submission(
    fixture: &mut Fixture,
    submission: crate::native_v2_contract::RunSubmission,
) -> (
    Arc<crate::v2_run_ledger::fake::FakeRunLedger>,
    crate::v2_run_ledger::StoredRun,
) {
    use crate::native_v2_admission::NativeV2Admission;
    use crate::native_v2_runner::NativeNodeRunner;
    use crate::native_v2_supervisor::{NativeV2Supervisor, RunEnvironment};
    use crate::v2_run_ledger::{RunLedger, CreateRun, fake::FakeRunLedger};
    use openengine_cluster_protocol::{
        RunId, IdempotencyKey, Sha256Digest, ConnectionKey, StaticConnectionValues,
    };
    let admitted = NativeV2Admission.admit(submission).await.unwrap();
    let run_id = RunId::new("issue-supervisor");
    let ledger = Arc::new(FakeRunLedger::new());
    ledger
        .create_or_get(CreateRun {
            run_id: run_id.clone(),
            submission_key: IdempotencyKey::new("issue-supervisor").unwrap(),
            submission_digest: Sha256Digest::new("0".repeat(64)).unwrap(),
            admitted: admitted.clone(),
        })
        .await
        .unwrap();
    let values = BTreeMap::from([(
        ConnectionKey::new("forge").unwrap(),
        StaticConnectionValues::new(BTreeMap::from([(
            EnvironmentVariableName::new("GITLAB_TOKEN").unwrap(),
            "fixture-token".into(),
        )]))
        .unwrap(),
    )]);
    let environment = RunEnvironment::exact(&admitted.runtime, None, values).unwrap();
    let driver = Arc::new(std::mem::replace(
        &mut fixture.adapter,
        adapter("source.gitlab", Arc::new(Store::default())),
    ));
    let runner = Arc::new(NativeNodeRunner::new(&admitted, driver.clone(), driver).unwrap());
    let supervisor = NativeV2Supervisor::new(
        run_id.clone(),
        ledger.clone(),
        runner,
        Arc::new(environment),
    );
    tokio::time::timeout(Duration::from_secs(10), supervisor.drive())
        .await
        .unwrap()
        .unwrap();
    let stored = ledger.get(&run_id).await.unwrap().unwrap();
    (ledger, stored)
}

#[tokio::test]
async fn forge_echo_and_rendering_do_not_impose_a_smaller_text_limit() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let task = tokio::spawn(serve_supported(listener, "source.gitlab", |request| {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["description"].as_str().unwrap().len(), 500_000);
        Json(json!({"iid":1,"description":body["description"],"description_html":"x".repeat(1_500_000)})).into_response()
    }));
    let mut adapter = adapter("source.gitlab", Arc::new(Store::default()));
    adapter.api = adapter.api.with_test_endpoint(&origin);
    run(
        &adapter,
        json!({"issues":[{"url":REPO,"title":"large body","body":"b".repeat(500_000)}]}),
    )
    .await
    .unwrap();
    task.abort();
}

#[tokio::test]
async fn network_failure_stops_the_list_and_a_later_execution_finishes_it() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let unavailable = Arc::new(AtomicBool::new(true));
    let fail = unavailable.clone();
    let count = Arc::new(AtomicUsize::new(0));
    let requests = count.clone();
    let task = tokio::spawn(serve_supported(listener, "source.gitlab", move |_| {
        requests.fetch_add(1, Ordering::SeqCst);
        if fail.load(Ordering::SeqCst) {
            return http_fixture::Response::disconnected();
        }
        Json(json!({"iid":1})).into_response()
    }));
    let mut adapter = adapter("source.gitlab", Arc::new(Store::default()));
    adapter.api = adapter.api.with_test_endpoint(&origin);
    let input = json!({"issues":[{"url":format!("{REPO}/-/issues/9"),"comments":["retry"]},{"url":REPO,"title":"following"}]});
    let error = run(&adapter, input.clone()).await.unwrap_err().to_string();
    assert!(error.contains("forge network failure") && error.contains("stopped the list"));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    unavailable.store(false, Ordering::SeqCst);
    assert!(run(&adapter, input).await.is_err());
    assert_eq!(count.load(Ordering::SeqCst), 1);
    task.abort();
}

#[tokio::test]
async fn retained_records_cannot_redirect_writes_outside_the_entry_destination() {
    let store = Arc::new(Store::default());
    let fixture = fixture("source.gitlab", store.clone()).await;
    let input = json!({"issues":[{"url":REPO,"title":"original","comments":["original"]}]});
    run(&fixture.adapter, input.clone()).await.unwrap();
    for value in store.values.lock().unwrap().values_mut() {
        if let IssuePublication::Confirmed(url) = value {
            *url = url.replace("acme/project", "acme/other");
        }
    }
    let error = run(&fixture.adapter, input).await.unwrap_err().to_string();
    assert!(error.contains("does not match its destination"));
    assert_eq!(fixture.calls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn cancellation_interrupts_a_stalled_forgejo_label_read_before_filing() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let seen = Arc::new(tokio::sync::Notify::new());
    let ready = seen.clone();
    let server = tokio::spawn(serve_supported(
        listener,
        "source.forgejo",
        move |request| {
            assert_eq!(request.uri.path(), "/repos/acme/project/labels");
            seen.notify_one();
            http_fixture::Response::stall_until_disconnect(Arc::new(tokio::sync::Notify::new()))
        },
    ));
    let mut adapter = adapter("source.forgejo", Arc::new(Store::default()));
    adapter.api = adapter.api.with_test_endpoint(&origin);
    let invocation = invocation(
        &adapter,
        json!({"issues":[{"url":REPO,"title":"not filed","labels":["bug"]}]}),
    )
    .await;
    let (cancel, control, _durable) =
        crate::native_v2_runner::test_support::control_with_capacity(4096);
    let execution = adapter.run(invocation, control);
    tokio::pin!(execution);
    tokio::select! {
        _=&mut execution=>panic!("execution completed before the stalled label read"),
        _=ready.notified()=>{},
    }
    cancel.send_replace(true);
    let error = tokio::time::timeout(Duration::from_secs(1), execution)
        .await
        .unwrap()
        .unwrap_err();
    assert!(error.to_string().contains("issue delivery cancelled"));
    server.abort();
}

mod azure;
mod boundaries;
mod failures;
mod numbered;
mod trackers;
mod versions;
