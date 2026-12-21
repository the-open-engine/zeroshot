//! Exercise production URL routing through the normal CLI input path, behind a TLS fixture proxy.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

struct Fixture {
    _directory: tempfile::TempDir,
    environment: BTreeMap<String, String>,
    requests: Arc<Mutex<Vec<String>>>,
    output: Mutex<Vec<u8>>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    async fn new(url: &str, gitlab: bool) -> Self {
        let body = if gitlab {
            json!({"iid":12,"web_url":url,"title":"Real issue title","description":"Real issue body."})
        } else {
            json!({"number":12,"html_url":url,"title":"Real issue title","body":"Real issue body."})
        };
        Self::with_body(body).await
    }

    async fn with_body(body: serde_json::Value) -> Self {
        use crate::source_code_provider::adapters::core::http_fixture::tls_with_names;
        let directory = tempfile::tempdir().assert_value();
        let ca = directory.path().join("ca.pem");
        let acceptor = tls_with_names(
            &ca,
            vec![
                "git.example".into(),
                "api.tenant.ghe.com".into(),
                "gitlab.com".into(),
            ],
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .assert_value();
        let proxy = format!("http://{}", listener.local_addr().assert_value());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let body = body.to_string();
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.assert_value();
                let connect = headers(&mut stream).await;
                captured.lock().unwrap().push(connect);
                stream
                    .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                    .await
                    .assert_value();
                let mut stream = acceptor.accept(stream).await.assert_value();
                let request = headers(&mut stream).await;
                captured.lock().unwrap().push(request);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.assert_value();
                stream.shutdown().await.assert_value();
            }
        });
        Self {
            _directory: directory,
            environment: BTreeMap::from([
                ("HTTPS_PROXY".into(), proxy),
                ("SSL_CERT_FILE".into(), ca.to_string_lossy().into()),
                ("OPENAI_API_KEY".into(), "model-test-token".into()),
            ]),
            requests,
            output: Mutex::new(Vec::new()),
            server,
        }
    }

    async fn execute(
        &self,
        command: NativeV2CliCommand,
        backend: &FakeBackend,
    ) -> Result<CliOutcome, NativeV2CliError> {
        let environment = |name: &str| self.environment.get(name).map(OsString::from);
        let mut output = Vec::new();
        let result = execute_native_v2_cli_with_context(
            command,
            &CliExecutionContext::new(backend, &environment),
            &mut NeverDetach,
            &mut output,
        )
        .await;
        *self.output.lock().unwrap() = output;
        result
    }
}

async fn headers(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> String {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        assert!(bytes.len() < 16 * 1024);
        bytes.push(stream.read_u8().await.assert_value());
    }
    String::from_utf8(bytes).assert_value()
}

fn change_command(directory: &std::path::Path, url: &str, template: &str) -> NativeV2CliCommand {
    task_from_command(
        directory,
        url,
        &[
            "--template",
            template,
            "--repository",
            "acme/change-repository",
            "--branch",
            "main",
            "--revision",
            "0123456789abcdef0123456789abcdef01234567",
        ],
    )
}

#[tokio::test]
async fn forge_issues_supply_real_tasks_without_selecting_the_change_repository() {
    for (url, selector, base, credential, route, authority) in [
        (
            "https://git.example/acme/issues/issues/12",
            "GH_HOST",
            "https://git.example",
            "GH_ENTERPRISE_TOKEN",
            "/api/v3/repos/acme/issues/issues/12",
            "git.example:443",
        ),
        (
            "https://git.example/install/acme/api/issues/12",
            "GH_HOST",
            "HTTPS://GIT.EXAMPLE:443/install/",
            "GH_ENTERPRISE_TOKEN",
            "/install/api/v3/repos/acme/api/issues/12",
            "git.example:443",
        ),
        (
            "https://git.example/acme/-/issues/12",
            "GH_HOST",
            "git.example",
            "GH_ENTERPRISE_TOKEN",
            "/api/v3/repos/acme/-/issues/12",
            "git.example:443",
        ),
        (
            "https://tenant.ghe.com/acme/-/issues/12",
            "GH_HOST",
            "tenant.ghe.com",
            "GH_TOKEN",
            "/repos/acme/-/issues/12",
            "api.tenant.ghe.com:443",
        ),
        (
            "https://tenant.ghe.com/acme/api/issues/12",
            "GH_HOST",
            "tenant.ghe.com",
            "GH_TOKEN",
            "/repos/acme/api/issues/12",
            "api.tenant.ghe.com:443",
        ),
        (
            "https://tenant.ghe.com:8443/acme/api/issues/12",
            "GH_HOST",
            "tenant.ghe.com:8443",
            "GH_TOKEN",
            "/repos/acme/api/issues/12",
            "api.tenant.ghe.com:8443",
        ),
        (
            "https://gitlab.com/acme/subgroup/api/-/issues/12",
            "GITLAB_HOST",
            "gitlab.com",
            "GITLAB_TOKEN",
            "/api/v4/projects/acme%2Fsubgroup%2Fapi/issues/12",
            "gitlab.com:443",
        ),
        (
            "https://git.example/install/acme/commit/issues/-/issues/12",
            "GITLAB_HOST",
            "https://git.example/install",
            "GITLAB_TOKEN",
            "/install/api/v4/projects/acme%2Fcommit%2Fissues/issues/12",
            "git.example:443",
        ),
        (
            "https://git.example/install/acme/api/issues/12",
            "FORGEJO_HOST",
            "https://git.example/install",
            "FORGEJO_TOKEN",
            "/install/api/v1/repos/acme/api/issues/12",
            "git.example:443",
        ),
    ] {
        let mut fixture = Fixture::new(url, selector == "GITLAB_HOST").await;
        fixture.environment.insert(selector.into(), base.into());
        fixture
            .environment
            .insert(credential.into(), "matched-forge-token".into());
        let command = change_command(
            fixture._directory.path(),
            &format!("{url}?view=1#comment"),
            "software-change",
        );
        let backend = FakeBackend::default();
        assert_eq!(
            fixture.execute(command, &backend).await.assert_value(),
            CliOutcome::Detached
        );
        let calls = backend.calls();
        let [Call::Submit { input, .. }] = calls.as_slice() else {
            panic!("unexpected calls: {calls:?}")
        };
        assert_eq!(input["issueNumber"], url);
        let task = input["task"].as_str().assert_value();
        assert!(
            task.contains("# Real issue title\n\nReal issue body."),
            "{task}"
        );
        assert!(task.ends_with(&format!("Issue: {url}\n")));
        assert!(!input.to_string().contains("matched-forge-token"));
        let output = String::from_utf8(fixture.output.lock().unwrap().clone()).assert_value();
        assert!(
            output.contains("\"source\":\"acme/change-repository@main#0123456789abcdef0123456789abcdef01234567\""),
            "{output}"
        );
        let requests = fixture.requests.lock().unwrap();
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert!(
            requests[0].starts_with(&format!("CONNECT {authority} ")),
            "{requests:?}"
        );
        assert!(
            requests[1].starts_with(&format!("GET {route} ")),
            "{requests:?}"
        );
        assert!(
            requests[1]
                .to_lowercase()
                .contains("authorization: bearer matched-forge-token\r\n")
        );
    }
}

#[tokio::test]
async fn standalone_hyphens_in_installation_prefixes_keep_forge_routing() {
    for (selector, credential, api) in [
        ("GH_HOST", "GH_ENTERPRISE_TOKEN", "v3"),
        ("GITLAB_HOST", "GITLAB_TOKEN", "v4"),
        ("FORGEJO_HOST", "FORGEJO_TOKEN", "v1"),
    ] {
        for prefix in ["/-/install", "/install/-", "/-/issues"] {
            let base = format!("https://git.example{prefix}");
            let gitlab = selector == "GITLAB_HOST";
            let (issue, route) = if gitlab {
                (
                    "acme/sub/api/-/work_items/12",
                    "projects/acme%2Fsub%2Fapi/issues/12",
                )
            } else {
                ("acme/api/issues/12", "repos/acme/api/issues/12")
            };
            let url = format!("{base}/{issue}");
            let mut fixture = Fixture::new(&url, gitlab).await;
            fixture.environment.insert(selector.into(), base);
            fixture
                .environment
                .insert(credential.into(), "matched-forge-token".into());
            let backend = FakeBackend::default();
            let result = fixture
                .execute(
                    change_command(
                        fixture._directory.path(),
                        &format!("{url}?view=1#comment"),
                        "software-change",
                    ),
                    &backend,
                )
                .await;
            assert!(result.is_ok(), "{selector} {prefix}: {result:?}");
            let calls = backend.calls();
            let [Call::Submit { input, .. }] = calls.as_slice() else {
                panic!("unexpected calls: {calls:?}")
            };
            assert_eq!(input["issueNumber"], url);
            let task = input["task"].as_str().assert_value();
            assert!(task.contains("# Real issue title\n\nReal issue body."));
            assert!(task.ends_with(&format!("Issue: {url}\n")));
            {
                let requests = fixture.requests.lock().unwrap();
                assert_eq!(requests.len(), 2, "{requests:?}");
                assert!(requests[1].starts_with(&format!("GET {prefix}/api/{api}/{route} ")));
                assert!(
                    requests[1]
                        .to_lowercase()
                        .contains("authorization: bearer matched-forge-token\r\n")
                );
            }

            // A syntactically valid prefix never authorizes a different installation.
            fixture.environment.insert(
                selector.into(),
                "https://git.example/other-installation".into(),
            );
            let backend = FakeBackend::default();
            assert!(
                fixture
                    .execute(
                        change_command(fixture._directory.path(), &url, "software-change"),
                        &backend,
                    )
                    .await
                    .is_err()
            );
            assert!(backend.calls().is_empty());
            assert_eq!(fixture.requests.lock().unwrap().len(), 2);
        }
    }
}

#[tokio::test]
async fn task_only_graph_reads_the_selected_forge_instance() {
    let url = "https://git.example/install/acme/api/issues/12";
    for (base, repository, independent_issue, api_version) in [
        (
            "https://git.example/install",
            "https://git.example/install/acme/code.git",
            false,
            "v1",
        ),
        (
            "https://git.example/code",
            "https://git.example/code/acme/code.git",
            true,
            "v3",
        ),
    ] {
        let mut fixture = Fixture::new(url, false).await;
        fixture
            .environment
            .insert("FORGEJO_TOKEN".into(), "matched-forge-token".into());
        fixture
            .environment
            .insert("FORGEJO_HOST".into(), base.into());
        if independent_issue {
            fixture
                .environment
                .insert("GH_HOST".into(), "https://git.example/install".into());
            fixture
                .environment
                .insert("GH_ENTERPRISE_TOKEN".into(), "issue-reader-token".into());
        }
        let command = task_from_command(
            fixture._directory.path(),
            url,
            &[
                "--template",
                "single-worker",
                "--source-provider",
                "source.forgejo",
                "--source-base-url",
                base,
                "--repository",
                repository,
                "--branch",
                "main",
                "--revision",
                "0123456789abcdef0123456789abcdef01234567",
            ],
        );
        let backend = FakeBackend::default();
        fixture.execute(command, &backend).await.assert_value();
        let calls = backend.calls();
        let [Call::Submit { input, .. }] = calls.as_slice() else {
            panic!("unexpected calls: {calls:?}")
        };
        assert!(input.get("issueNumber").is_none());
        assert!(
            input["task"]
                .as_str()
                .assert_value()
                .contains("Real issue body.")
        );
        let requests = fixture.requests.lock().unwrap();
        assert!(requests[1].starts_with(&format!(
            "GET /install/api/{api_version}/repos/acme/api/issues/12 "
        )));
    }
}

#[tokio::test]
async fn local_changes_use_the_same_issue_reader() {
    let url = "https://gitlab.com/acme/api/-/issues/12";
    let mut fixture = Fixture::new(url, true).await;
    fixture
        .environment
        .insert("GITLAB_TOKEN".into(), "matched-forge-token".into());
    let mut command = change_command(fixture._directory.path(), url, "single-worker");
    let NativeV2CliCommand::Run(run) = &mut command else {
        panic!("run")
    };
    run.target = None;
    run.repository = None;
    run.branch = None;
    run.revision = None;
    // Local hosts select their own default size rather than the named target's `small` size.
    std::fs::write(
        fixture._directory.path().join("runtime.json"),
        json!({"harness":"codex","provider":"openai","model":"opaque-model"}).to_string(),
    )
    .assert_value();
    let backend = FakeBackend::default();
    let outcome = fixture.execute(command, &backend).await;
    assert!(outcome.is_ok(), "{outcome:?}");
    let calls = backend.calls();
    let [Call::Submit { input, .. }] = calls.as_slice() else {
        panic!("unexpected calls: {calls:?}")
    };
    assert!(input.get("issueNumber").is_none());
    assert!(
        input["task"]
            .as_str()
            .assert_value()
            .contains("Real issue body.")
    );
}

#[tokio::test]
async fn unknown_mismatched_and_ambiguous_instances_send_no_credentials_or_submission() {
    let url = "https://git.example/install/acme/api/issues/12";
    for selectors in [
        vec![],
        vec![("GH_HOST", "other.example")],
        vec![("GH_HOST", "git.example:8443")],
        vec![("GH_HOST", "https://git.example/wrong")],
        vec![("GH_HOST", "git.example"), ("GITLAB_HOST", "git.example")],
        vec![
            ("GH_HOST", "https://git.example/install"),
            ("FORGEJO_HOST", "https://git.example/install"),
        ],
    ] {
        let mut fixture = Fixture::new(url, false).await;
        fixture
            .environment
            .insert("GH_ENTERPRISE_TOKEN".into(), "must-not-leave".into());
        fixture
            .environment
            .insert("GITLAB_TOKEN".into(), "must-not-leave".into());
        fixture
            .environment
            .insert("FORGEJO_TOKEN".into(), "must-not-leave".into());
        for (name, value) in selectors {
            fixture.environment.insert(name.into(), value.into());
        }
        let backend = FakeBackend::default();
        let result = fixture
            .execute(
                change_command(fixture._directory.path(), url, "software-change"),
                &backend,
            )
            .await;
        assert!(result.is_err(), "expected refusal");
        assert!(fixture.requests.lock().unwrap().is_empty());
        assert!(backend.calls().is_empty());
        assert!(!result.assert_error().to_string().contains("must-not-leave"));
    }
}

#[tokio::test]
async fn source_selection_cannot_rebind_issue_credentials() {
    let url = "https://git.example/install/acme/api/issues/12";
    for (provider, selector, base, credential) in [
        (
            "source.github",
            "GH_HOST",
            "https://git.example/wrong",
            "GH_ENTERPRISE_TOKEN",
        ),
        (
            "source.forgejo",
            "FORGEJO_HOST",
            "https://other.example/install",
            "FORGEJO_TOKEN",
        ),
        ("source.forgejo", "FORGEJO_HOST", "", "FORGEJO_TOKEN"),
    ] {
        let mut fixture = Fixture::new(url, false).await;
        fixture.environment.insert(selector.into(), base.into());
        fixture
            .environment
            .insert(credential.into(), "must-not-leave".into());
        let command = task_from_command(
            fixture._directory.path(),
            url,
            &[
                "--template",
                "single-worker",
                "--source-provider",
                provider,
                "--source-base-url",
                "https://git.example/install",
                "--repository",
                "https://git.example/install/acme/code.git",
                "--branch",
                "main",
                "--revision",
                "0123456789abcdef0123456789abcdef01234567",
            ],
        );
        let backend = FakeBackend::default();
        assert!(fixture.execute(command, &backend).await.is_err());
        assert!(fixture.requests.lock().unwrap().is_empty());
        assert!(backend.calls().is_empty());
    }
}

#[tokio::test]
async fn changed_issue_identity_and_pull_requests_cannot_become_change_tasks() {
    let url = "https://git.example/acme/api/issues/12";
    let valid = json!({"number":12,"html_url":url,"title":"Title","body":"Body"});
    for (field, value) in [
        ("number", json!(13)),
        (
            "html_url",
            json!("https://other.example/acme/api/issues/12"),
        ),
        (
            "html_url",
            json!("https://git.example/acme/other/issues/12"),
        ),
        (
            "pull_request",
            json!({"url":"https://git.example/api/v3/repos/acme/api/pulls/12"}),
        ),
        ("title", json!("")),
        ("body", json!({"unexpected":"shape"})),
    ] {
        let mut body = valid.clone();
        body[field] = value;
        let mut fixture = Fixture::with_body(body).await;
        fixture
            .environment
            .insert("GH_HOST".into(), "git.example".into());
        fixture
            .environment
            .insert("GH_ENTERPRISE_TOKEN".into(), "matched-forge-token".into());
        let backend = FakeBackend::default();
        assert!(
            fixture
                .execute(
                    change_command(fixture._directory.path(), url, "software-change"),
                    &backend
                )
                .await
                .is_err()
        );
        assert!(backend.calls().is_empty());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn per_host_native_logins_read_issues_without_ambient_tokens() {
    for (program, url, script) in [
        (
            "gh",
            "https://git.example/acme/api/issues/12",
            "[ \"$*\" = 'auth token --hostname git.example' ] || exit 7\nprintf 'native-issue-token\\n'",
        ),
        (
            "glab",
            "https://git.example/acme/sub/api/-/issues/12",
            "[ \"$*\" = 'auth git-credential get' ] || exit 7\nIFS= read -r protocol\nIFS= read -r host\n[ \"$protocol\" = protocol=https ] && [ \"$host\" = host=git.example ] || exit 8\nprintf 'protocol=https\\nhost=git.example\\npassword=native-issue-token\\n\\n'",
        ),
    ] {
        let mut fixture = Fixture::new(url, program == "glab").await;
        openengine_cluster_testkit::fixture::write_executable(
            &fixture._directory.path().join(program),
            format!("#!/bin/sh\n{script}\n"),
            0o700,
        )
        .assert_value();
        fixture.environment.insert(
            "PATH".into(),
            fixture._directory.path().to_string_lossy().into(),
        );
        fixture.environment.insert(
            "HOME".into(),
            fixture._directory.path().to_string_lossy().into(),
        );
        let backend = FakeBackend::default();
        fixture
            .execute(
                change_command(fixture._directory.path(), url, "software-change"),
                &backend,
            )
            .await
            .assert_value();
        let requests = fixture.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[1]
                .to_lowercase()
                .contains("authorization: bearer native-issue-token\r\n")
        );
    }
}

#[tokio::test]
async fn gitlab_issue_and_work_item_inputs_keep_the_returned_canonical_link() {
    for (base, repository) in [
        ("https://gitlab.com", "acme/subgroup/api"),
        ("https://git.example/install", "acme/subgroup/api"),
    ] {
        let canonical = format!("{base}/{repository}/-/work_items/12");
        for route in ["issues", "work_items"] {
            let mut fixture = Fixture::new(&canonical, true).await;
            fixture
                .environment
                .insert("GITLAB_HOST".into(), base.into());
            fixture
                .environment
                .insert("GITLAB_TOKEN".into(), "issue-token".into());
            let input_url = format!("{base}/{repository}/-/{route}/12?view=1#note");
            let backend = FakeBackend::default();
            let result = fixture
                .execute(
                    change_command(fixture._directory.path(), &input_url, "software-change"),
                    &backend,
                )
                .await;
            assert!(result.is_ok(), "{result:?}");
            let calls = backend.calls();
            let [Call::Submit { input, .. }] = calls.as_slice() else {
                panic!("unexpected calls: {calls:?}")
            };
            assert_eq!(input["issueNumber"], canonical);
            let task = input["task"].as_str().assert_value();
            assert!(
                task.contains("# Real issue title\n\nReal issue body."),
                "{task}"
            );
            assert!(task.ends_with(&format!("Issue: {canonical}\n")), "{task}");
            let requests = fixture.requests.lock().unwrap();
            assert_eq!(requests.len(), 2);
            assert!(
                requests[1].starts_with(&format!(
                    "GET {}/api/v4/projects/acme%2Fsubgroup%2Fapi/issues/12 ",
                    if base.ends_with("/install") {
                        "/install"
                    } else {
                        ""
                    }
                )),
                "{requests:?}"
            );
        }
    }
}

#[tokio::test]
async fn github_repository_case_canonicalization_keeps_the_returned_link() {
    for base in [
        "https://git.example",
        "https://git.example/install",
        "https://tenant.ghe.com",
    ] {
        let canonical = format!("{base}/Acme/API/issues/12");
        let mut fixture = Fixture::new(&canonical, false).await;
        fixture.environment.insert("GH_HOST".into(), base.into());
        let credential = if base.ends_with(".ghe.com") {
            "GH_TOKEN"
        } else {
            "GH_ENTERPRISE_TOKEN"
        };
        fixture
            .environment
            .insert(credential.into(), "issue-token".into());
        let backend = FakeBackend::default();
        let result = fixture
            .execute(
                change_command(
                    fixture._directory.path(),
                    &format!("{base}/acme/api/issues/12"),
                    "software-change",
                ),
                &backend,
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        let calls = backend.calls();
        let [Call::Submit { input, .. }] = calls.as_slice() else {
            panic!("unexpected calls: {calls:?}")
        };
        assert_eq!(input["issueNumber"], canonical);
        assert!(
            input["task"]
                .as_str()
                .assert_value()
                .ends_with(&format!("Issue: {canonical}\n"))
        );
        assert_eq!(fixture.requests.lock().unwrap().len(), 2);
    }
}

#[tokio::test]
async fn canonical_gitlab_links_cannot_change_instance_repository_or_iid() {
    let url = "https://git.example/install/acme/sub/api/-/issues/12";
    let valid = json!({"iid":12,"web_url":"https://git.example/install/acme/sub/api/-/work_items/12","title":"Title","description":"Body"});
    for (field, value) in [
        ("iid", json!(13)),
        (
            "web_url",
            json!("https://other.example/install/acme/sub/api/-/work_items/12"),
        ),
        (
            "web_url",
            json!("https://git.example:8443/install/acme/sub/api/-/work_items/12"),
        ),
        (
            "web_url",
            json!("https://git.example/other/acme/sub/api/-/work_items/12"),
        ),
        (
            "web_url",
            json!("https://git.example/install/acme/sub/other/-/work_items/12"),
        ),
        (
            "web_url",
            json!("https://git.example/install/acme/sub/api/-/work_items/13"),
        ),
        (
            "web_url",
            json!("https://git.example/install/acme/sub/api/-/merge_requests/12"),
        ),
    ] {
        let mut body = valid.clone();
        body[field] = value;
        let mut fixture = Fixture::with_body(body).await;
        fixture
            .environment
            .insert("GITLAB_HOST".into(), "https://git.example/install".into());
        fixture
            .environment
            .insert("GITLAB_TOKEN".into(), "issue-token".into());
        let backend = FakeBackend::default();
        assert!(
            fixture
                .execute(
                    change_command(fixture._directory.path(), url, "software-change"),
                    &backend,
                )
                .await
                .is_err()
        );
        assert_eq!(fixture.requests.lock().unwrap().len(), 2);
        assert!(backend.calls().is_empty());
    }
}

#[tokio::test]
async fn disjoint_installations_on_one_origin_select_only_the_complete_instance() {
    for (url, route, token, gitlab) in [
        (
            "https://git.example/github/acme/api/issues/12",
            "/github/api/v3/repos/acme/api/issues/12",
            "github-token",
            false,
        ),
        (
            "https://git.example/gitlab/acme/sub/api/-/work_items/12",
            "/gitlab/api/v4/projects/acme%2Fsub%2Fapi/issues/12",
            "gitlab-token",
            true,
        ),
        (
            "https://git.example/forgejo/acme/api/issues/12",
            "/forgejo/api/v1/repos/acme/api/issues/12",
            "forgejo-token",
            false,
        ),
    ] {
        let mut fixture = Fixture::new(url, gitlab).await;
        for (name, value) in [
            ("GH_HOST", "https://git.example/github"),
            ("GITLAB_HOST", "https://git.example/gitlab"),
            ("FORGEJO_HOST", "https://git.example/forgejo"),
            ("GH_ENTERPRISE_TOKEN", "github-token"),
            ("GITLAB_TOKEN", "gitlab-token"),
            ("FORGEJO_TOKEN", "forgejo-token"),
        ] {
            fixture.environment.insert(name.into(), value.into());
        }
        let backend = FakeBackend::default();
        let result = fixture
            .execute(
                change_command(fixture._directory.path(), url, "software-change"),
                &backend,
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        let calls = backend.calls();
        let [Call::Submit { input, .. }] = calls.as_slice() else {
            panic!("unexpected calls: {calls:?}")
        };
        assert_eq!(input["issueNumber"], url);
        let requests = fixture.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[1].starts_with(&format!("GET {route} ")),
            "{requests:?}"
        );
        assert!(
            requests[1]
                .to_lowercase()
                .contains(&format!("authorization: bearer {token}\r\n")),
            "{requests:?}"
        );
    }
}

#[tokio::test]
async fn report_only_pull_request_reads_survive_a_deleted_fork() {
    use openengine_cluster_protocol::{
        EnvironmentVariableName, FieldName, PayloadType, RecordField, ResourceRequest,
        StaticConnectionValues,
    };
    let base = "https://git.example";
    for (provider, url, key, body) in [
        (
            "source.github",
            "https://git.example/acme/app/pull/12",
            "GH_TOKEN",
            json!({"number":12,"head":{"repo":null}}),
        ),
        (
            "source.gitlab",
            "https://git.example/acme/app/-/merge_requests/12",
            "GITLAB_TOKEN",
            json!({"iid":12,"source_project_id":null}),
        ),
        (
            "source.forgejo",
            "https://git.example/acme/app/pulls/12",
            "FORGEJO_TOKEN",
            json!({"number":12,"head":null}),
        ),
    ] {
        let mut body = body;
        body["web_url"] = json!(url);
        body["html_url"] = json!(url);
        body["title"] = json!("Archived change");
        body["body"] = json!("Original proposal.");
        body["description"] = body["body"].clone();
        let fixture = Fixture::with_body(body).await;
        let connection = StaticConnectionValues::new(
            [
                (key, "checked-token"),
                ("RESOURCE_PROVIDER", provider),
                ("RESOURCE_BASE_URL", base),
            ]
            .into_iter()
            .map(|(k, v)| (EnvironmentVariableName::new(k).unwrap(), v.to_owned()))
            .collect(),
        )
        .unwrap();
        let request = ResourceRequest {
            submission_key: None,
            url: url.to_owned(),
            connection: None,
            branch: None,
            revision: None,
            input: PayloadType::Record {
                fields: BTreeMap::from([(
                    FieldName::new("task").unwrap(),
                    RecordField {
                        required: true,
                        value_type: PayloadType::String,
                    },
                )]),
            },
        };
        let prepared = crate::native_v2_review::resource::resolve_connection(
            &request,
            &connection,
            &crate::native_v2_review::resource::ResourceNetwork::from_snapshot(
                &fixture.environment,
            ),
        )
        .await
        .unwrap();
        let task = prepared.initial_input["task"].as_str().unwrap();
        assert!(task.contains("Archived change") && task.contains("Original proposal."));
        assert!(prepared.source.is_none());
        assert_eq!(
            fixture.requests.lock().unwrap().len(),
            2,
            "one CONNECT and one PR read"
        );
    }
}

#[tokio::test]
async fn explicit_checkout_pins_fork_and_issue_without_adding_graph_fields() {
    use crate::native_v2_review::resource::{
        ResourceNetwork, ResourceOptions, ResourceRequest, resolve_connection_with,
    };
    let connection = serde_json::from_value(json!({
        "GH_TOKEN":"token", "RESOURCE_PROVIDER":"source.github", "RESOURCE_BASE_URL":"https://git.example"
    })).unwrap();
    for (path, is_pr) in [("pull", true), ("issues", false)] {
        let url = format!("https://git.example/acme/app/{path}/12");
        let fixture = Fixture::with_body(json!({
            "number":12, "html_url":url, "title":"Retry", "body":"Problem description",
            "default_branch":"trunk", "clone_url":"https://git.example/acme/app.git", "sha":"c".repeat(40),
            "base":{"ref":"trunk","sha":"a".repeat(40),"repo":{
                "full_name":"acme/app","clone_url":"https://git.example/acme/app.git"}},
            "head":{"ref":"fix","sha":"b".repeat(40),"repo":{
                "full_name":"fork/app","html_url":"https://git.example/fork/app"}}
        })).await;
        let request: ResourceRequest = serde_json::from_value(json!({"url":url,
            "input":{"kind":"record","fields":{"task":{"required":true,"type":{"kind":"string"}}}}
        }))
        .unwrap();
        let network = ResourceNetwork::from_snapshot(&fixture.environment);
        let prepared = resolve_connection_with(
            &request,
            &connection,
            &network,
            ResourceOptions {
                checkout: true,
                authored: Some(&if is_pr {
                    json!({"task":"Fix retries"})
                } else {
                    json!({})
                }),
            },
        )
        .await
        .unwrap();
        assert_eq!(prepared.initial_input.as_object().unwrap().len(), 1);
        let task = prepared.initial_input["task"].as_str().unwrap();
        assert!(task.contains("Problem description"));
        let source = prepared.source.unwrap();
        assert_eq!(source.branch.as_str(), "trunk");
        if is_pr {
            assert!(task.starts_with("Fix retries"));
            assert_eq!(source.revision.as_str(), "b".repeat(40));
            let comparison = source.comparison.unwrap();
            assert_eq!(comparison.head_repository.as_str(), "fork/app");
            assert_eq!(comparison.head_branch.as_str(), "fix");
            assert_eq!(comparison.base_revision.as_str(), "a".repeat(40));
        } else {
            assert_eq!(source.revision.as_str(), "c".repeat(40));
            assert!(source.comparison.is_none());
        }
    }
}
