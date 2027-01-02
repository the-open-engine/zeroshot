use super::*;
use crate::native_v2_cli::{BuiltinGraphTemplate, TemplateDelivery};
use openengine_cluster_testkit::assertions::AssertValue;

#[path = "file_workflow_tests.rs"]
mod file_workflows;
#[path = "profile_results_tests.rs"]
mod profile_results;

#[test]
fn serve_api_retains_the_local_one_argument_entry_point() {
    let future = serve("127.0.0.1:0".parse().assert_value());
    drop(future);
}

struct Server {
    url: String,
    task: tokio::task::JoinHandle<()>,
    root: std::path::PathBuf,
    workspace: String,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn state(root: std::path::PathBuf, origin: &str) -> UiState {
    UiState::new(
        LocalRunProfileStore::new(root.clone()),
        runs::NativeRunHistory::new(root.join("state")),
        origin,
        "local",
    )
    .assert_value()
}
async fn server() -> Server {
    let root = std::env::temp_dir().join(format!("zeroshot-ui-test-{}", uuid::Uuid::now_v7()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .assert_value();
    let authority = listener.local_addr().assert_value().to_string();
    let state = state(root.clone(), &format!("http://{authority}"));
    let workspace = state.workspace.id.clone();
    let app = router(state, false);
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.assert_value();
    });
    Server {
        url: format!("http://{authority}"),
        task,
        root,
        workspace,
    }
}
fn profile_request() -> Value {
    json!({
        "name":"browser-test",
        "graph":BuiltinGraphTemplate::SingleWorker
            .materialize(TemplateDelivery::None)
            .assert_value(),
        "runtime":{
            "harness":"codex", "provider":"openai", "size":"small",
            "nodes":{"worker":{"kind":"agent","model":"opaque-model"}}
        },
        "expectedRevision":null
    })
}
#[tokio::test]
async fn selected_wait_workers_connect_validate_and_save_each_fixed_input() {
    let server = server().await;
    let client = reqwest::Client::new();
    let bootstrap: Value = client
        .get(format!("{}/ui/api/bootstrap", server.url))
        .send()
        .await
        .assert_value()
        .json()
        .await
        .assert_value();
    for (worker_id, input, kind) in [
        ("request_wait", "durationMs", "integer"),
        ("request_wait", "dueAt", "string"),
        ("request_inbox", "fromRunId", "string"),
    ] {
        let wait = bootstrap["workers"]
            .as_array()
            .assert_value()
            .iter()
            .find(|worker| worker["id"] == worker_id)
            .assert_value();
        let mut request = profile_request();
        request["name"] = json!(format!("wait-{input}"));
        request["runtime"]["workspaceCheckpoints"] = json!(true);
        let mut node = wait["node"].clone();
        node["name"] = json!("worker");
        request["graph"]["root"]["children"][0] = node;
        request["runtime"]["nodes"]["worker"] = wait["runtimeBinding"].clone();
        let fixed_input = wait["node"]["input"].clone();
        for action in [
            json!({"kind":"run_input_field", "name":"deadline", "type":{"kind":kind}, "required":true}),
            json!({"kind":"connect", "target":{"node":"worker","input":input}, "source":{"kind":"run_input","path":["deadline"]}}),
            json!({"kind":"run_input_field", "before":"deadline", "name":"renamed", "type":{"kind":kind}, "required":true}),
        ] {
            let response = client
                .post(format!("{}/ui/api/data", server.url))
                .json(
                    &json!({"graph":request["graph"],"runtime":request["runtime"],"action":action}),
                )
                .send()
                .await
                .assert_value();
            assert_eq!(response.status(), StatusCode::OK);
            let document: Value = response.json().await.assert_value();
            request["graph"] = document["graph"].clone();
            request["runtime"] = document["runtime"].clone();
            assert_eq!(
                request["graph"]["root"]["children"][0]["input"],
                fixed_input
            );
            let response = client
                .post(format!("{}/ui/api/validate", server.url))
                .json(&document)
                .send()
                .await
                .assert_value();
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "{}",
                response.text().await.assert_value()
            );
        }
        let response = client
            .post(format!("{}/ui/api/profiles", server.url))
            .header("x-zeroshot-workspace", &server.workspace)
            .json(&request)
            .send()
            .await
            .assert_value();
        assert_eq!(response.status(), StatusCode::OK);
        let saved: Value = response.json().await.assert_value();
        let shown: Value = client
            .get(format!("{}/ui/api/profiles/wait-{input}", server.url))
            .send()
            .await
            .assert_value()
            .json()
            .await
            .assert_value();
        assert_eq!(saved, shown);
        assert_eq!(shown["profile"]["graph"], request["graph"]);
        let restored: RuntimePlan =
            serde_json::from_value(shown["profile"]["runtime"].clone()).assert_value();
        let authored: RuntimePlan =
            serde_json::from_value(request["runtime"].clone()).assert_value();
        assert!(restored.workspace_checkpoints);
        assert_eq!(restored, authored);
    }
}

#[tokio::test]
async fn direct_profile_handlers_round_trip_without_a_transport() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("profile-ui-handlers");
    let state = state(root.as_path().to_owned(), "https://target.example");
    let workspace = state.workspace.id.clone();

    let Json(bootstrap) = bootstrap(State(state.clone())).await.assert_value();
    assert_eq!(bootstrap["workspace"]["kind"], "local");
    assert_eq!(bootstrap["workspace"]["id"], workspace);
    let Json(empty) = list(State(state.clone())).await.assert_value();
    assert_eq!(empty["profiles"], json!([]));

    let mut headers = HeaderMap::new();
    headers.insert("x-zeroshot-workspace", workspace.parse().assert_value());
    let request = profile_request();
    let Json(saved) = save(
        State(state.clone()),
        headers,
        Ok(Bytes::from(request.to_string())),
    )
    .await
    .assert_value();
    assert_eq!(saved["profile"]["name"], "browser-test");

    let Json(profiles) = list(State(state.clone())).await.assert_value();
    assert_eq!(profiles["profiles"].as_array().assert_value().len(), 1);
    let Json(shown) = show(State(state.clone()), Path("browser-test".to_owned()))
        .await
        .assert_value();
    assert_eq!(shown, saved);
    let error = show(State(state), Path("bad/name".to_owned()))
        .await
        .err()
        .assert_value();
    assert_eq!(error.code, "invalid_profile");
}

#[tokio::test]
async fn browser_resolves_saved_profiles_without_persisting_their_expanded_nodes() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("profile-ui-imports");
    let state = state(root.as_path().to_owned(), "https://local.example");
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-zeroshot-workspace",
        state.workspace.id.parse().assert_value(),
    );
    let child = profile_request();
    let _ = save(
        State(state.clone()),
        headers.clone(),
        Ok(Bytes::from(child.to_string())),
    )
    .await
    .assert_value();

    let mut parent = child;
    parent["name"] = json!("parent");
    parent["graph"]["root"]["children"] = json!([
        {"kind": "profile", "name": "draft", "profile": "browser-test"},
        {"kind": "succeed", "name": "complete", "output": {"kind": "null"}, "bindings": []}
    ]);
    parent["runtime"]["nodes"] = json!({});
    let document = json!({"graph":parent["graph"],"runtime":parent["runtime"]});
    let result = validate(State(state.clone()), Ok(Bytes::from(document.to_string()))).await;
    assert!(result.is_ok());

    let Json(saved) = save(
        State(state.clone()),
        headers.clone(),
        Ok(Bytes::from(parent.to_string())),
    )
    .await
    .assert_value();
    assert_eq!(saved["profile"]["graph"], parent["graph"]);
    assert_eq!(saved["profile"]["runtime"], parent["runtime"]);

    parent["graph"]["root"]["children"][0]["profile"] = json!("parent");
    parent["expectedRevision"] = saved["revision"].clone();
    let error = save(State(state), headers, Ok(Bytes::from(parent.to_string())))
        .await
        .err()
        .assert_value();
    assert_eq!(error.code, "invalid_profile");
    assert!(error.message.contains("profile import cycle"));
}

#[tokio::test]
async fn direct_authoring_and_validation_handlers_preserve_drafts_and_reject_bad_json() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("profile-ui-validation");
    let state = state(root.as_path().to_owned(), "https://target.example");
    let request = profile_request();
    let document = json!({"graph":request["graph"],"runtime":request["runtime"]});
    let Json(valid) = validate(State(state.clone()), Ok(Bytes::from(document.to_string())))
        .await
        .assert_value();
    assert_eq!(valid, json!({"valid":true}));

    let data_request = json!({
        "graph": request["graph"],
        "runtime": request["runtime"],
        "action": {
            "kind":"run_input_field", "name":"request",
            "type":{"kind":"string"}, "required":true
        }
    });
    let Json(authored) = data_author(
        State(state.clone()),
        Ok(Bytes::from(data_request.to_string())),
    )
    .await
    .assert_value();
    assert_eq!(
        authored["graph"]["initialInput"]["fields"]["request"]["type"],
        json!({"kind":"string"})
    );

    for malformed in ["{", r#"{"graph":null,"runtime":null,"extra":true}"#] {
        let error = validate(State(state.clone()), Ok(Bytes::from(malformed.to_owned())))
            .await
            .err()
            .assert_value();
        assert_eq!(error.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error.code, "invalid_profile");
        assert!(error.message.contains("Invalid profile JSON"));
    }
}

#[tokio::test]
async fn helper_failures_keep_stable_problem_categories() {
    struct RefusesSerialization;
    impl serde::Serialize for RefusesSerialization {
        fn serialize<S>(&self, _serializer: S) -> Result<S::Ok, S::Error>
        where
            S: serde::Serializer,
        {
            use serde::ser::Error as _;
            Err(S::Error::custom("fixture refusal"))
        }
    }

    let serialization = encoded(RefusesSerialization).err().assert_value();
    assert_eq!(serialization.code, "profile_store_error");
    assert!(serialization.message.contains("fixture refusal"));
    let operation = blocking::<()>(|| Err(NativeV2CliError::Local("store offline".into())))
        .await
        .err()
        .assert_value();
    assert_eq!(operation.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(operation.message.contains("store offline"));
    assert!(
        local_error(std::io::Error::other("disk offline"))
            .to_string()
            .contains("disk offline")
    );

    let mapped: ApiError = workspace::WorkspaceError {
        status: 99,
        code: "fixture",
        message: "invalid status".into(),
    }
    .into();
    assert_eq!(mapped.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(mapped.code, "fixture");
}
#[tokio::test]
async fn browser_save_is_cli_visible_and_conflicts_are_atomic() {
    let server = server().await;
    let client = reqwest::Client::new();
    let url = format!("{}/ui/api/profiles", server.url);
    let request = profile_request();
    let first = client
        .post(&url)
        .header("x-zeroshot-workspace", &server.workspace)
        .json(&request)
        .send()
        .await
        .assert_value();
    assert_eq!(first.status(), StatusCode::OK);
    let saved: Value = first.json().await.assert_value();
    let store = LocalRunProfileStore::new(server.root.clone());
    let shown = store
        .show(RunProfileSelector {
            name: RunProfileName::new("browser-test").assert_value(),
            scope: RunProfileScope::User,
        })
        .assert_value();
    assert_eq!(
        serde_json::to_value(&shown).assert_value(),
        saved["profile"]
    );
    assert_eq!(
        client
            .post(&url)
            .header("x-zeroshot-workspace", &server.workspace)
            .json(&request)
            .send()
            .await
            .assert_value()
            .status(),
        StatusCode::CONFLICT
    );
    let mut update = request;
    update["expectedRevision"] = saved["revision"].clone();
    update["runtime"]["nodes"]["worker"]["model"] = json!("updated-model");
    let (a, b) = tokio::join!(
        client
            .post(&url)
            .header("x-zeroshot-workspace", &server.workspace)
            .json(&update)
            .send(),
        client
            .post(&url)
            .header("x-zeroshot-workspace", &server.workspace)
            .json(&update)
            .send()
    );
    let statuses = [a.assert_value().status(), b.assert_value().status()];
    assert!(statuses.contains(&StatusCode::OK));
    assert!(statuses.contains(&StatusCode::CONFLICT));
}
#[tokio::test]
async fn invalid_profile_never_enters_store() {
    let server = server().await;
    let client = reqwest::Client::new();
    let mut request = profile_request();
    request["runtime"]["nodes"] = json!({});
    let response = client
        .post(format!("{}/ui/api/profiles", server.url))
        .header("x-zeroshot-workspace", &server.workspace)
        .json(&request)
        .send()
        .await
        .assert_value();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let problem: Value = response.json().await.assert_value();
    assert_eq!(problem["code"], "invalid_profile");
    assert!(!server.root.join("profiles.json").exists());
}
#[tokio::test]
async fn a_refusal_lists_a_bounded_number_of_problems_and_counts_the_rest() {
    let diagnostic = |index: usize| GraphDiagnostic {
        severity: openengine_cluster_protocol::DiagnosticSeverity::Error,
        code: openengine_cluster_protocol::GraphDiagnosticCode::UndefinedRead,
        message: format!("problem {index}"),
        path: Vec::new(),
        related_nodes: Vec::new(),
    };
    let body = |count: usize| async move {
        let error = ApiError {
            diagnostics: (0..count).map(diagnostic).collect(),
            ..ApiError::invalid("graph verification rejected the graph".into())
        };
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .assert_value();
        serde_json::from_slice::<Value>(&bytes).assert_value()
    };
    let many = body(LISTED_DIAGNOSTICS + 7).await;
    let listed = many["details"]["diagnostics"].as_array().assert_value();
    assert_eq!(listed.len(), LISTED_DIAGNOSTICS);
    assert_eq!(listed[0]["message"], "problem 0");
    assert_eq!(many["details"]["omitted"], 7);
    let few = body(2).await;
    assert_eq!(
        few["details"]["diagnostics"]
            .as_array()
            .assert_value()
            .len(),
        2
    );
    assert!(few["details"].get("omitted").is_none());
}

#[tokio::test]
async fn validation_reports_every_graph_problem_with_the_path_to_its_node() {
    let server = server().await;
    let client = reqwest::Client::new();
    let mut request = profile_request();
    let root = &mut request["graph"]["root"]["children"];
    root[0]["inputBindings"][0]["value"]["path"] = json!(["missing"]);
    root[1]["branches"][0]["when"]["value"]["name"] = json!("ghost");
    let validate = |document: Value| {
        let client = client.clone();
        let url = format!("{}/ui/api/validate", server.url);
        async move {
            let response = client.post(url).json(&document).send().await.assert_value();
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            response.json::<Value>().await.assert_value()
        }
    };
    let problem = validate(json!({"graph": request["graph"], "runtime": request["runtime"]})).await;
    let diagnostics = problem["details"]["diagnostics"].as_array().assert_value();
    assert!(diagnostics.len() >= 2, "{problem}");
    // The text still names the first problem and counts the rest; the list holds them all.
    let message = problem["message"].as_str().assert_value();
    assert!(message.contains(diagnostics[0]["message"].as_str().assert_value()));
    assert!(message.contains(&format!("(and {} more diagnostic", diagnostics.len() - 1)));
    for owner in ["worker", "worker_result"] {
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic["path"]
                    .as_array()
                    .assert_value()
                    .iter()
                    .rfind(|segment| segment["kind"] == "node")
                    .is_some_and(|segment| segment["name"] == owner)
            }),
            "no problem at {owner}: {problem}"
        );
    }

    // A profile refused before the graph check has a message and no list.
    let mut unbound = profile_request();
    unbound["runtime"]["nodes"] = json!({});
    let problem = validate(json!({"graph": unbound["graph"], "runtime": unbound["runtime"]})).await;
    assert_eq!(problem["code"], "invalid_profile");
    assert!(problem.get("details").is_none(), "{problem}");
}
#[tokio::test]
async fn profile_writes_require_one_matching_workspace_identity() {
    let server = server().await;
    let client = reqwest::Client::new();
    let url = format!("{}/ui/api/profiles", server.url);
    for identities in [
        vec![],
        vec!["another-workspace"],
        vec![server.workspace.as_str(), server.workspace.as_str()],
    ] {
        let mut request = client.post(&url).json(&profile_request());
        for identity in identities {
            request = request.header("x-zeroshot-workspace", identity);
        }
        let response = request.send().await.assert_value();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let problem: Value = response.json().await.assert_value();
        assert_eq!(problem["code"], "workspace_changed");
        assert!(
            problem["message"]
                .as_str()
                .assert_value()
                .contains("Reload")
        );
        assert!(!server.root.join("profiles.json").exists());
    }
}
#[tokio::test]
async fn a_replaced_store_rejects_an_old_tabs_new_profile_without_a_revision() {
    let server = server().await;
    std::fs::remove_dir_all(&server.root).assert_value();
    let replacement = LocalRunProfileStore::new(server.root.clone());
    let new_identity = replacement.workspace_id().assert_value();
    assert_ne!(new_identity, server.workspace);
    let response = reqwest::Client::new()
        .post(format!("{}/ui/api/profiles", server.url))
        .header("x-zeroshot-workspace", &server.workspace)
        .json(&profile_request())
        .send()
        .await
        .assert_value();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let problem: Value = response.json().await.assert_value();
    assert_eq!(problem["code"], "workspace_changed");
    assert!(!server.root.join("profiles.json").exists());
}
#[tokio::test]
async fn authoring_returns_only_a_draft_and_uses_the_browser_boundary() {
    let server = server().await;
    let client = reqwest::Client::new();
    let url = format!("{}/ui/api/authoring", server.url);
    let mut request = profile_request();
    request.as_object_mut().assert_value().remove("name");
    request
        .as_object_mut()
        .assert_value()
        .remove("expectedRevision");
    request["runtime"] =
        json!({"harness":"","provider":"","nodes":{"worker":{"kind":"agent","model":""}}});
    request["graph"]["root"] = json!({
        "kind":"seq", "name":"run", "state":{"kind":"record","fields":{}},
        "children":[{"kind":"fail","name":"failed","reason":"old_reason"}],
        "promotedStatePaths":[]
    });
    request["action"] =
        json!({"kind":"failure_reason","terminal":"failed","reason":"budget_exhausted"});
    let response = client.post(&url).json(&request).send().await.assert_value();
    assert_eq!(response.status(), StatusCode::OK);
    let result: Value = response.json().await.assert_value();
    assert_eq!(
        result["graph"]["root"]["children"][0]["reason"],
        "budget_exhausted"
    );
    assert_eq!(result["runtime"], request["runtime"]);
    assert!(result.get("profile").is_none());
    assert!(!server.root.join("profiles.json").exists());
    for reason in ["unhandled", "runtime_failed", "runtime_lost"] {
        request["action"]["reason"] = json!(reason);
        assert_eq!(
            client
                .post(&url)
                .json(&request)
                .send()
                .await
                .assert_value()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        client
            .post(&url)
            .header("origin", "https://untrusted.example")
            .json(&request)
            .send()
            .await
            .assert_value()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert!(!server.root.join("profiles.json").exists());
}
#[tokio::test]
async fn local_browser_boundary_rejects_foreign_origins_and_dns_rebinding() {
    let server = server().await;
    let client = reqwest::Client::new();
    let url = format!("{}/ui/api/profiles", server.url);
    for header in [
        ("origin", "https://untrusted.example"),
        ("host", "untrusted.example"),
        ("sec-fetch-site", "cross-site"),
    ] {
        let response = client
            .get(&url)
            .header(header.0, header.1)
            .send()
            .await
            .assert_value();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let response = client.post(&url).body("{}").send().await.assert_value();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}
#[tokio::test]
async fn static_assets_and_bootstrap_are_native_and_self_contained() {
    let server = server().await;
    let client = reqwest::Client::new();
    let page = client
        .get(format!("{}/ui/", server.url))
        .send()
        .await
        .assert_value();
    assert_eq!(page.status(), StatusCode::OK);
    assert!(
        page.headers()["content-security-policy"]
            .to_str()
            .assert_value()
            .contains("worker-src 'self'")
    );
    assert!(
        page.text()
            .await
            .assert_value()
            .contains("Profiles · Zeroshot")
    );
    let bootstrap: Value = client
        .get(format!("{}/ui/api/bootstrap", server.url))
        .send()
        .await
        .assert_value()
        .json()
        .await
        .assert_value();
    assert_eq!(bootstrap["templates"].as_array().assert_value().len(), 12);
    assert_eq!(bootstrap["workers"].as_array().assert_value().len(), 11);
    assert!(
        bootstrap["workers"]
            .as_array()
            .assert_value()
            .iter()
            .any(|worker| worker["id"] == "request_wait"
                && worker["runtimeBinding"] == serde_json::json!({"kind":"request"}))
    );
    let inbox = bootstrap["workers"]
        .as_array()
        .assert_value()
        .iter()
        .find(|worker| worker["id"] == "request_inbox")
        .assert_value();
    assert_eq!(inbox["runtimeBinding"], json!({"kind":"request"}));
    assert_eq!(
        inbox["node"]["worker"],
        crate::native_v2_request::inbox::INBOX_WORKER_REF
    );
    assert_eq!(
        inbox["node"]["signals"],
        json!({"inbox":["received","timeout"]})
    );
    assert!(bootstrap["runtimeSchema"]["$defs"].is_object());
}

#[cfg(feature = "contributed-harnesses")]
#[tokio::test]
async fn host_selected_catalog_and_validation_keep_contributions_local() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("harness-catalog-host");
    let local = state(root.as_path().to_owned(), "https://target.example");
    let mut target = local.clone();
    target.workspace.kind = "target";
    let Json(local_catalog) = bootstrap(State(local.clone())).await.assert_value();
    let Json(target_catalog) = bootstrap(State(target.clone())).await.assert_value();
    let contains_opencode = |catalog: &Value| {
        catalog["harnesses"]
            .as_array()
            .assert_value()
            .iter()
            .any(|entry| entry["id"] == "opencode")
    };
    assert!(contains_opencode(&local_catalog));
    assert!(!contains_opencode(&target_catalog));
    assert!(!contains_opencode(
        &crate::workspace::catalog().assert_value()
    ));
    let request = profile_request();
    let graph: GraphSpec = serde_json::from_value(request["graph"].clone()).assert_value();
    let mut runtime: RuntimePlan =
        serde_json::from_value(request["runtime"].clone()).assert_value();
    runtime.harness = openengine_cluster_protocol::HarnessId::new("opencode").assert_value();
    assert!(admit(&local, &graph, &runtime, None).await.is_ok());
    assert!(admit(&target, &graph, &runtime, None).await.is_err());
    assert!(
        crate::workspace::validate_profile(&graph, &runtime)
            .await
            .is_err()
    );
}

#[cfg(feature = "contributed-harnesses")]
#[tokio::test]
async fn setup_accepts_bootstrap_lanes_and_keeps_contributions_local() {
    let root = openengine_cluster_testkit::TemporaryDirectory::for_test("setup-host-registry");
    let local = state(root.as_path().to_owned(), "https://target.example");
    let mut target = local.clone();
    target.workspace.kind = "target";
    let Json(catalog) = bootstrap(State(local.clone())).await.assert_value();
    let Json(target_catalog) = bootstrap(State(target.clone())).await.assert_value();
    let mut contributed = 0;
    for lane in catalog["setupLanes"].as_array().assert_value() {
        let request = json!({"runtime": {
            "harness":lane["harness"], "provider":lane["provider"], "nodes": {
                "worker":{"kind":"agent", "model":"caller-owned"}
            }
        }});
        let bytes = Bytes::from(serde_json::to_vec(&request).assert_value());
        let Json(prepared) = setup(State(local.clone()), Ok(bytes.clone()))
            .await
            .assert_value();
        assert!(
            prepared["requirements"]
                .get(lane["connectionKey"].as_str().assert_value())
                .is_some()
        );
        let core = crate::workspace::profile_setup(request);
        let hosted = setup(State(target.clone()), Ok(bytes)).await;
        let supported = target_catalog["setupLanes"]
            .as_array()
            .assert_value()
            .iter()
            .any(|entry| {
                entry["harness"] == lane["harness"] && entry["provider"] == lane["provider"]
            });
        if supported {
            assert!(core.is_ok());
            assert!(hosted.is_ok());
        } else {
            contributed += 1;
            assert!(core.is_err());
            assert!(hosted.is_err());
        }
    }
    assert!(contributed > 0);
}

#[tokio::test]
async fn setup_discovers_access_without_saving_and_keeps_the_browser_boundary() {
    let server = server().await;
    let client = reqwest::Client::new();
    let url = format!("{}/ui/api/setup", server.url);
    let request = json!({"runtime":{
        "harness":"codex", "provider":"openai", "nodes":{
            "worker":{"kind":"agent", "model":"caller-owned"}
        }
    }});
    let result: Value = client
        .post(&url)
        .json(&request)
        .send()
        .await
        .assert_value()
        .error_for_status()
        .assert_value()
        .json()
        .await
        .assert_value();
    assert_eq!(result["requirements"], json!({"openai":["OPENAI_API_KEY"]}));
    assert_eq!(
        result["runtime"]["nodes"]["worker"]["model"],
        "caller-owned"
    );
    assert!(!server.root.join("profiles.json").exists());
    let response = client
        .post(&url)
        .header("origin", "https://untrusted.example")
        .json(&request)
        .send()
        .await
        .assert_value();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn request_catalog_contract_validates_and_round_trips_saved_profile() {
    let server = server().await;
    let client = reqwest::Client::new();
    let catalog = crate::workspace::catalog().assert_value();
    let ask = catalog["workers"]
        .as_array()
        .assert_value()
        .iter()
        .find(|worker| worker["id"] == "request_ask")
        .assert_value();
    assert_eq!(ask["node"]["worker"], "builtin.request.ask@1");
    assert_eq!(ask["runtimeBinding"], json!({"kind":"request"}));
    let text = include_str!("../../../docs/guides/ask-a-person.md");
    let document = |name: &str| -> Value {
        let marker = format!("```json title=\"{name}\"\n");
        serde_json::from_str(
            text.split_once(&marker)
                .assert_value()
                .1
                .split_once("```")
                .assert_value()
                .0,
        )
        .assert_value()
    };
    let request = json!({"name":"ask-person","graph":document("graph.json"),"runtime":document("runtime.json"),"expectedRevision":null});
    let response = client
        .post(format!("{}/ui/api/validate", server.url))
        .json(&json!({"graph":request["graph"],"runtime":request["runtime"]}))
        .send()
        .await
        .assert_value();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{}",
        response.text().await.assert_value()
    );
    let response = client
        .post(format!("{}/ui/api/profiles", server.url))
        .header("x-zeroshot-workspace", &server.workspace)
        .json(&request)
        .send()
        .await
        .assert_value();
    assert_eq!(response.status(), StatusCode::OK);
    let saved: Value = response.json().await.assert_value();
    assert_eq!(saved["profile"]["graph"], request["graph"]);
    let restored: RuntimePlan =
        serde_json::from_value(saved["profile"]["runtime"].clone()).assert_value();
    let authored: RuntimePlan = serde_json::from_value(request["runtime"].clone()).assert_value();
    assert_eq!(restored, authored);
}
