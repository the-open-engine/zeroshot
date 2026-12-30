//! Installed hosts address exact tasks only through the authenticated private listener.
use super::*;
use openengine_cluster_client::{
    ClusterClient, ClientError, RunSubscriptionClient, RunSubscriptionEvent,
    websocket::{DialedWebSocketTransport, WebSocketTransport},
};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderValue};
use zeroshot_engine::native_v2_target_authority::{
    NativeV2TargetAuthority, NativeV2TargetServer, TargetBootstrapKey, TargetControllerFactory,
    TargetAuthorityError, OECP_PATH, OPERATOR_DIAGNOSTICS_PATH_PREFIX,
};

async fn connect(endpoint: &str, token: Option<&str>) -> DialedWebSocketTransport {
    let mut request = endpoint.into_client_request().unwrap();
    if let Some(token) = token {
        request.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
    }
    let (socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    WebSocketTransport::new(socket)
}

fn assert_not_found(error: ClientError) {
    assert!(
        matches!(error, ClientError::Rpc(error) if error.data.as_ref().is_some_and(|data| data.code == NOT_FOUND))
    );
}

async fn private_server(
    root: &Path,
    authority: Arc<NativeV2TargetAuthority>,
    identity: ConnectionIdentity,
) -> (
    std::net::SocketAddr,
    String,
    tokio::task::JoinHandle<std::io::Result<()>>,
    String,
) {
    let key_path = root.join("bootstrap-key");
    fs::write(&key_path, "07".repeat(32)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let bootstrap_key = TargetBootstrapKey::load_and_unlink(&key_path).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let endpoint = format!("ws://{address}{OECP_PATH}");
    let server = Arc::new(
        NativeV2TargetServer::new_private(authority.clone(), identity, &endpoint, bootstrap_key)
            .unwrap(),
    );
    let serving = tokio::spawn(server.serve(listener));
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let token = "ab".repeat(32);
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[7; 32]).unwrap());
    let mut ciphertext = token.as_bytes().to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key([11; 12]),
        Aad::from(b"zeroshot-capsule-bootstrap-v1"),
        &mut ciphertext,
    )
    .unwrap();
    let encode = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(
        http.post(format!("http://{address}{TARGET_PRIVATE_BOOTSTRAP_PATH}"))
            .json(&json!({"nonce":encode(&[11; 12]), "ciphertext":encode(&ciphertext)}))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    (address, endpoint, serving, token)
}

#[tokio::test]
async fn private_factory_tasks_keep_exact_observation_and_control_with_public_origins() {
    for same_origin in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let (factory, files) = factory(&root);
        let authority = Arc::new(factory.target_authority());
        let controller = authority.controller().await.unwrap();
        let task = RunId::new("0192b3c4-d5e6-7f80-9123-456789abcdef");
        let public = if same_origin {
            task.clone()
        } else {
            RunId::new("0192b3c4-d5e6-7f80-9123-456789abcdee")
        };
        let (address, endpoint, serving, token) =
            private_server(&root, authority.clone(), files.identity.clone()).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        for token in [None, Some("wrong-token")] {
            let mut request = endpoint.as_str().into_client_request().unwrap();
            if let Some(token) = token {
                request.headers_mut().insert(
                    "Authorization",
                    HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
                );
            }
            let error = tokio_tungstenite::connect_async(request).await.unwrap_err();
            assert!(
                matches!(error, tokio_tungstenite::tungstenite::Error::Http(response) if response.status() == 401)
            );
        }
        let transport = connect(&endpoint, Some(&token)).await;
        let client = ClusterClient::new(&transport);
        client.initialize().await.unwrap();
        let request: TargetRunRequest = serde_json::from_value(json!({
            "runId":task, "submission":super::super::submission(false), "connections":{}
        }))
        .unwrap();
        factory
            .submit_hosted_with_origin(&controller, (request, None, public.clone()))
            .await
            .unwrap();
        assert_eq!(
            client
                .run_status(RunStatusParams::new(task.clone()))
                .await
                .unwrap()
                .run_id,
            task
        );
        let listed = client.run_list(RunListParams {}).await.unwrap();
        assert_eq!(listed.runs.len(), 1);
        assert_eq!(listed.runs[0].run_id, task);
        let subscriptions = RunSubscriptionClient::new(&transport);
        let (watch, mut events) = subscriptions
            .run_watch(RunWatchParams {
                run_id: task.clone(),
                part_id: None,
                from_cursor: None,
            })
            .await
            .unwrap();
        assert_eq!(watch.run_id, task);
        let (logs, _log_events) = subscriptions
            .run_logs(RunLogsParams {
                no_follow: false,
                tail: None,
                through_cursor: None,
                run_id: task.clone(),
                part_id: None,
                from_cursor: None,
                execution: None,
            })
            .await
            .unwrap();
        assert_eq!(logs.run_id, task);
        if !same_origin {
            assert_not_found(
                client
                    .run_force(RunForceParams {
                        run_id: public.clone(),
                        part_id: None,
                    })
                    .await
                    .unwrap_err(),
            );
        }
        let stopped = client
            .run_force(RunForceParams {
                run_id: task.clone(),
                part_id: None,
            })
            .await
            .unwrap();
        assert_eq!(stopped.run_id, task);
        assert!(matches!(stopped.status, RunStatus::Finished { .. }));
        tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(event) = events.next().await {
                if let RunSubscriptionEvent::Event(event) = event.unwrap() {
                    assert_eq!(event.run_id, task);
                    if matches!(event.status, RunStatus::Finished { .. }) {
                        return;
                    }
                }
            }
            panic!("private watch ended before task settlement");
        })
        .await
        .unwrap();
        let stored = SqliteRunLedger::open(root.join("host/runs.sqlite3"))
            .unwrap()
            .get(&task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.admitted.public_run_id, Some(public.clone()));
        if !same_origin {
            assert_not_found(
                client
                    .run_status(RunStatusParams::new(public.clone()))
                    .await
                    .unwrap_err(),
            );
        }
        let url = format!(
            "http://{address}{OPERATOR_DIAGNOSTICS_PATH_PREFIX}{}",
            task.as_str()
        );
        assert_eq!(http.get(&url).send().await.unwrap().status(), 401);
        assert_eq!(
            http.get(&url)
                .bearer_auth(&token)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        serving.abort();
        let _ = serving.await;

        // Public direct sessions retain the verified lineage boundary. A private token or task
        // identifier cannot select the private adapter on that listener.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let endpoint = format!("ws://{address}{OECP_PATH}");
        let server = Arc::new(
            NativeV2TargetServer::new_direct(authority, files.identity, &endpoint).unwrap(),
        );
        let serving = tokio::spawn(server.serve(listener));
        let transport = connect(&endpoint, Some(&token)).await;
        let client = ClusterClient::new(&transport);
        client.initialize().await.unwrap();
        if same_origin {
            assert_eq!(
                client
                    .run_status(RunStatusParams::new(task.clone()))
                    .await
                    .unwrap()
                    .run_id,
                task
            );
        } else {
            assert_not_found(
                client
                    .run_status(RunStatusParams::new(task.clone()))
                    .await
                    .unwrap_err(),
            );
            assert_not_found(
                client
                    .run_force(RunForceParams {
                        run_id: task.clone(),
                        part_id: None,
                    })
                    .await
                    .unwrap_err(),
            );
        }
        assert_eq!(
            http.get(format!(
                "http://{address}{OPERATOR_DIAGNOSTICS_PATH_PREFIX}{}",
                task.as_str()
            ))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .status(),
            404
        );
        serving.abort();
        let _ = serving.await;
    }
}

struct RetainedFactory(Arc<NativeV2PlatformController>);
#[async_trait]
impl TargetControllerFactory for RetainedFactory {
    fn supports_request_ask(&self) -> bool {
        true
    }
    fn supports_run_suspension(&self) -> bool {
        true
    }
    fn supports_workspace_recovery(&self) -> bool {
        true
    }
    async fn create(&self) -> Result<Arc<NativeV2PlatformController>, TargetAuthorityError> {
        Ok(self.0.clone())
    }
    async fn submit(
        &self,
        _: &NativeV2PlatformController,
        _: TargetRunRequest,
    ) -> Result<TargetRunReceipt, TargetAuthorityError> {
        Err(TargetAuthorityError::invalid("fixture only resumes"))
    }
}

#[tokio::test]
async fn private_parked_answers_keep_task_receipts_and_do_not_retarget_stale_controls() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let (_, files) = factory(&root);
    let (controller, ledger, allocator) = super::super::fixture(false).await;
    let controller = Arc::new(controller);
    let authority = Arc::new(NativeV2TargetAuthority::new(Arc::new(RetainedFactory(
        controller.clone(),
    ))));
    let (_, endpoint, serving, token) = private_server(&root, authority, files.identity).await;
    let transport = connect(&endpoint, Some(&token)).await;
    let client = ClusterClient::new(&transport);
    client.initialize().await.unwrap();
    let task = RunId::new("0192b3c4-d5e6-7f80-9123-456789abcdea");
    let public = RunId::new("0192b3c4-d5e6-7f80-9123-456789abcdeb");
    let mut value = serde_json::to_value(super::super::submission(false)).unwrap();
    value["graph"]["root"]["children"][0]["output"] = json!({"kind":"record","fields":{}});
    let mut next = value["graph"]["root"]["children"][0].clone();
    next["name"] = json!("next-question");
    value["graph"]["root"]["children"]
        .as_array_mut()
        .unwrap()
        .insert(1, next);
    value["runtime"]["nodes"]["next-question"] = json!({"kind":"request"});
    let submission: RunSubmission = serde_json::from_value(value).unwrap();
    let environment = RunEnvironment::exact(&submission.runtime, None, Default::default()).unwrap();
    controller
        .submit_hosted_with_exact_environment(
            (
                RunSubmitParams {
                    run_id: task.clone(),
                    submission,
                },
                None,
                RunAdmissionOrigin {
                    run_id: public.clone(),
                    original_input: None,
                },
            ),
            environment,
            RunSourceCredentials::default(),
        )
        .await
        .unwrap();
    let question = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(RunSuspension::Request { request, .. }) = ledger
                .get(&task)
                .await
                .unwrap()
                .unwrap()
                .snapshot
                .suspension
            {
                break request.id;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let page = client.inbox_list(InboxListParams::default()).await.unwrap();
    assert_eq!(page.requests.len(), 1);
    assert_eq!(page.requests[0].run_id, task);
    assert_eq!(page.requests[0].request_id, question);
    let mut show = InboxShowParams::new(task.clone());
    show.request_id = Some(question.clone());
    assert_eq!(client.inbox_show(show).await.unwrap().request.id, question);
    assert_eq!(
        client
            .run_vectors(RunVectorsParams {
                run_id: task.clone(),
                part_id: None,
                after: None,
                limit: None,
            })
            .await
            .unwrap()
            .run_id,
        task
    );
    assert_not_found(
        client
            .run_status(RunStatusParams::new(public.clone()))
            .await
            .unwrap_err(),
    );
    let mut answer = RunResumeParams::new(task.clone());
    answer.from = Some(RunResumeFrom::Answer {
        request_id: Some(question),
        signals: [(
            FieldName::new("decision").unwrap(),
            EnumLabel::new("approve").unwrap(),
        )]
        .into(),
        output: json!({}),
    });
    let receipt = client.run_resume(answer).await.unwrap();
    assert_eq!(receipt.run_id, task);
    let successor = allocator.links.lock().unwrap().get(&task).cloned().unwrap();
    assert_ne!(successor, task);
    assert_eq!(
        ledger
            .get(&successor)
            .await
            .unwrap()
            .unwrap()
            .admitted
            .public_run_id,
        Some(public)
    );
    let before = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let stored = ledger.get(&successor).await.unwrap().unwrap();
            if stored.snapshot.suspension.is_some() {
                break stored.snapshot;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let stopped = client
        .run_force(RunForceParams {
            run_id: task.clone(),
            part_id: None,
        })
        .await
        .unwrap();
    assert_eq!(stopped.run_id, task);
    // A stale task cannot use its former grant to stop or otherwise select its successor.
    assert_eq!(allocator.links.lock().unwrap().get(&task), Some(&successor));
    assert_eq!(
        ledger.get(&successor).await.unwrap().unwrap().snapshot,
        before
    );
    assert_eq!(
        client
            .run_status(RunStatusParams::new(task.clone()))
            .await
            .unwrap()
            .run_id,
        task
    );
    serving.abort();
    let _ = serving.await;
}
