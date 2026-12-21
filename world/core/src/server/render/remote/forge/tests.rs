//! All HTTP fixtures bind loopback and bypass inherited proxy settings.
use super::*;
use super::super::parse_remote_spec;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
};

struct Reply {
    head: String,
    body: Vec<u8>,
    header_delay: Duration,
    body_delay: Duration,
    body_interval: Duration,
}

impl Reply {
    fn json(payload: Value) -> Self {
        Self::body(200, serde_json::to_vec(&payload).unwrap(), "")
    }

    fn body(status: u16, body: Vec<u8>, headers: &str) -> Self {
        Self {
            head: format!(
                "HTTP/1.1 {status} Fixture\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n",
                body.len()
            ),
            body,
            header_delay: Duration::ZERO,
            body_delay: Duration::ZERO,
            body_interval: Duration::ZERO,
        }
    }

    fn next(mut self, header: &str) -> Self {
        self.head = self
            .head
            .replace("\r\n\r\n", &format!("\r\n{header}\r\n\r\n"));
        self
    }
}

struct Mock {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Mock {
    fn new(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let (stop, stopped) = mpsc::channel();
        let thread = thread::spawn(move || {
            for reply in replies {
                let (mut stream, _) = loop {
                    if stopped.try_recv().is_ok() {
                        return;
                    }
                    match listener.accept() {
                        Ok(connection) => break connection,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(e) => panic!("accept: {e}"),
                    }
                };
                let request = read_request(&mut stream);
                recorded.lock().unwrap().push(request);
                thread::sleep(reply.header_delay);
                let _ = stream.write_all(reply.head.as_bytes());
                thread::sleep(reply.body_delay);
                if reply.body_interval.is_zero() {
                    let _ = stream.write_all(&reply.body);
                } else {
                    for byte in reply.body {
                        if stream.write_all(&[byte]).is_err() {
                            break;
                        }
                        thread::sleep(reply.body_interval);
                    }
                }
            }
        });
        Self {
            base,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn requests(&self) -> Vec<url::Url> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| {
                let lower = request.to_ascii_lowercase();
                assert!(lower.contains("\r\nuser-agent: zeroshot-world\r\n"));
                assert!(lower.contains("\r\naccept: application/json\r\n"));
                assert!(!lower.contains("authorization:"));
                let target = request.split_whitespace().nth(1).unwrap();
                url::Url::parse(&format!("{}{target}", self.base)).unwrap()
            })
            .collect()
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> String {
    // Darwin inherits the listener's nonblocking mode; timeouts do not clear it.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
        assert!(request.len() < 16_384);
    }
    String::from_utf8(request).unwrap()
}

#[test]
fn fragmented_requests_on_initially_nonblocking_connections_complete() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    client
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    // Force Darwin's accepted-socket state on every platform, including Linux.
    stream.set_nonblocking(true).unwrap();
    let (started, ready) = mpsc::channel();
    let (completed, request) = mpsc::channel();
    let worker = thread::spawn(move || {
        started.send(()).unwrap();
        completed.send(read_request(&mut stream)).unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]")
            .unwrap();
    });
    ready.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(
        request.recv_timeout(Duration::from_millis(50)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    let first = "GET /repos HTTP/1.1\r\nHost: localhost\r\n";
    client.write_all(first.as_bytes()).unwrap();
    assert!(matches!(
        request.recv_timeout(Duration::from_millis(50)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    let last = "User-Agent: zeroshot-world\r\nAccept: application/json\r\n\r\n";
    client.write_all(last.as_bytes()).unwrap();
    assert_eq!(
        request.recv_timeout(Duration::from_secs(2)).unwrap(),
        format!("{first}{last}")
    );
    let mut response = String::new();
    client.read_to_string(&mut response).unwrap();
    assert_eq!(response, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]");
    worker.join().unwrap();
}

fn client() -> Client {
    client_builder(Duration::from_secs(2))
        .no_proxy()
        .build()
        .unwrap()
}

fn org(forge: Forge) -> OrgSpec {
    OrgSpec {
        name: "acme".into(),
        forge,
    }
}

fn repo(forge: Forge, name: &str, stars: u64) -> Value {
    let url = format!("https://{}/acme/{name}.git", forge.host());
    match forge {
        Forge::GitHub => json!({"name": name, "clone_url": url, "stargazers_count": stars}),
        Forge::GitLab => json!({"name": "Human readable project", "path": name,
            "http_url_to_repo": url, "star_count": stars, "visibility": "public"}),
        Forge::Codeberg => json!({"name": name, "clone_url": url, "stars_count": stars}),
    }
}

fn payload(forge: Forge, repos: Value) -> Value {
    if forge == Forge::GitHub {
        json!({"items": repos})
    } else {
        repos
    }
}

fn names(repos: &[RemoteSpec]) -> Vec<&str> {
    repos.iter().map(|r| r.repo_name.as_str()).collect()
}

#[test]
fn account_parsing_preserves_forge_and_local_path_precedence() {
    let cwd = tempfile::tempdir().unwrap();
    assert_eq!(
        parse_org_spec(" @acme/ ", cwd.path()),
        Some(org(Forge::GitHub))
    );
    for forge in [Forge::GitHub, Forge::GitLab, Forge::Codeberg] {
        for prefix in ["", "https://", "http://"] {
            let raw = format!("{prefix}{}/acme/", forge.host());
            assert_eq!(parse_org_spec(&raw, cwd.path()), Some(org(forge)));
        }
        let repository = format!("{}/acme/project", forge.host());
        assert!(parse_org_spec(&repository, cwd.path()).is_none());
        assert_eq!(
            parse_remote_spec(&repository, cwd.path())
                .unwrap()
                .repo_name,
            "project"
        );
        let local = format!("{}/acme", forge.host());
        std::fs::create_dir_all(cwd.path().join(&local)).unwrap();
        assert!(parse_org_spec(&local, cwd.path()).is_none());
    }
    std::fs::create_dir(cwd.path().join("@local")).unwrap();
    for raw in [
        "",
        "@",
        "@..",
        "@a/b",
        "@a?b",
        "@local",
        "github.com/acme?x=y",
        "https://codeberg.org/acme#fragment",
        "https://gitlab.com.evil/acme",
        "https://unknown.example/acme",
        "git@codeberg.org:acme/project.git",
    ] {
        assert!(parse_org_spec(raw, cwd.path()).is_none(), "{raw}");
    }
    for raw in [
        "https://self-hosted.example/a/b.git",
        "ssh://git@self-hosted.example/a/b",
        "git@self-hosted.example:a/b.git",
        "https://gitlab.com/group/subgroup/project.git",
    ] {
        assert_eq!(parse_remote_spec(raw, cwd.path()).unwrap().url, raw);
    }
}

#[test]
fn repository_parsing_preserves_literal_tree_segments() {
    let cwd = tempfile::tempdir().unwrap();
    for host in [
        "github.com",
        "gitlab.com",
        "bitbucket.org",
        "codeberg.org",
        "forge.example:8443",
        "github.com.example",
    ] {
        for path in ["tree/Repo.git", "Org/tree", "Group/tree/Repo.git"] {
            for raw in [
                format!("https://{host}/{path}"),
                format!("ssh://git@{host}/{path}"),
                format!("git://{host}/{path}"),
            ] {
                let spec = parse_remote_spec(&raw, cwd.path()).unwrap();
                assert_eq!(spec.url, raw, "{raw}");
                assert_eq!(spec.branch, None, "{raw}");
                assert_eq!(
                    spec.repo_name,
                    if path == "Org/tree" { "tree" } else { "Repo" }
                );
            }
        }
    }
    for raw in [
        "https://gitlab.com/Group/Repo/tree/Child.git",
        "https://bitbucket.org/Org/Repo/tree/Child.git",
        "https://codeberg.org/Org/Repo/tree/Child.git",
        "https://forge.example:8443/Org/Repo/tree/Child.git",
        "git@gitlab.com:Group/tree/Repo.git",
        "git@bitbucket.org:Org/tree/Repo.git",
        "git@codeberg.org:Org/tree/Repo.git",
        "git@forge.example:Org/tree/Repo.git",
        "git@github.com:Org/Repo/tree/Child.git",
        "ssh://git@github.com/Org/Repo/tree/Child.git",
        "git://github.com/Org/Repo/tree/Child.git",
        "https://github.com/Org/Repo/other/tree/main",
        "https://github.com/Org/Repo/tree/",
        "https://github.com/Org/Repo.git?path=/tree/main",
    ] {
        let spec = parse_remote_spec(raw, cwd.path()).unwrap();
        assert_eq!(spec.url, raw, "{raw}");
        assert_eq!(spec.branch, None, "{raw}");
    }
}

#[test]
fn github_branch_links_use_the_host_and_repository_path() {
    let cwd = tempfile::tempdir().unwrap();
    for (raw, url, name, branch) in [
        (
            "https://github.com/Org/Repo/tree/main",
            "https://github.com/Org/Repo",
            "Repo",
            "main",
        ),
        (
            "http://github.com/Org/Repo/tree/feature/topic/",
            "http://github.com/Org/Repo",
            "Repo",
            "feature/topic",
        ),
        (
            "https://GITHUB.COM/tree/Repo/tree/feature/tree/topic",
            "https://github.com/tree/Repo",
            "Repo",
            "feature/tree/topic",
        ),
        (
            "https://github.com/Org/tree/tree/main",
            "https://github.com/Org/tree",
            "tree",
            "main",
        ),
        (
            "github.com/Org/Repo/tree/feature/topic",
            "https://github.com/Org/Repo",
            "Repo",
            "feature/topic",
        ),
        (
            "https://github.com/Org/Repo/tree/main?tab=readme#section",
            "https://github.com/Org/Repo",
            "Repo",
            "main",
        ),
    ] {
        let spec = parse_remote_spec(raw, cwd.path()).unwrap();
        assert_eq!(spec.url, url, "{raw}");
        assert_eq!(spec.repo_name, name, "{raw}");
        assert_eq!(spec.branch.as_deref(), Some(branch), "{raw}");
    }
    for (raw, expected) in [
        ("Org/Repo", "https://github.com/Org/Repo.git"),
        ("tree/Repo.git", "https://github.com/tree/Repo.git"),
        (
            "gitlab.com/Group/tree/Repo.git",
            "https://gitlab.com/Group/tree/Repo.git",
        ),
    ] {
        let spec = parse_remote_spec(raw, cwd.path()).unwrap();
        assert_eq!(spec.url, expected, "{raw}");
        assert_eq!(spec.branch, None, "{raw}");
    }
    std::fs::create_dir_all(cwd.path().join("tree/Repo")).unwrap();
    for raw in ["tree/Repo", "./tree/Repo", "/tree/Repo", "~/tree/Repo"] {
        assert!(parse_remote_spec(raw, cwd.path()).is_none(), "{raw}");
    }
}

#[tokio::test]
async fn all_forges_paginate_rank_filter_and_keep_stable_ties() {
    for forge in [Forge::GitHub, Forge::GitLab, Forge::Codeberg] {
        let mut fork = repo(forge, "fork", 99_000);
        if forge == Forge::GitLab {
            fork["forked_from_project"] = json!({"id": 7});
        } else {
            fork["fork"] = json!(true);
        }
        let mut archive = repo(forge, "archive", 80_000);
        archive["archived"] = json!(true);
        let mut private = repo(forge, "private", 90_000);
        if forge == Forge::GitLab {
            private["visibility"] = json!("private");
        } else {
            private["private"] = json!(true);
        }
        let first = json!([repo(forge, "low", 2), repo(forge, ".github", 1_000_000),
            repo(forge, "tie-first", 50), fork, archive, private, {"name": "missing-url"}]);
        let second = json!([repo(forge, "top", 100), repo(forge, "tie-second", 50)]);
        let last = json!([repo(forge, "top", 100), repo(forge, "zero", 0)]);
        let mock = Mock::new(vec![
            Reply::json(payload(forge, first))
                .next("Link: <https://untrusted.invalid/?page=2>; rel=\"next\""),
            Reply::json(payload(forge, second)).next("X-Next-Page: 3"),
            Reply::json(payload(forge, last)).next("X-Next-Page: "),
        ]);
        let repos = fetch_from_api(&client(), &org(forge), &mock.base, 4)
            .await
            .unwrap();
        assert_eq!(names(&repos), ["top", "tie-first", "tie-second", "low"]);
        assert_eq!(
            repos[0].url,
            format!("https://{}/acme/top.git", forge.host())
        );
        let requests = mock.requests();
        assert_eq!(requests.len(), if forge == Forge::GitHub { 2 } else { 3 });
        for (index, request) in requests.iter().enumerate() {
            assert_eq!(
                request.path(),
                if forge == Forge::GitHub {
                    "/search/repositories"
                } else if forge == Forge::GitLab {
                    "/groups/acme/projects"
                } else {
                    "/orgs/acme/repos"
                }
            );
            let query: std::collections::BTreeMap<_, _> =
                request.query_pairs().into_owned().collect();
            assert_eq!(query["page"], (index + 1).to_string());
            assert_eq!(
                query[if forge == Forge::Codeberg {
                    "limit"
                } else {
                    "per_page"
                }],
                "100"
            );
            if forge == Forge::GitHub {
                assert_eq!(query["q"], "user:acme fork:false archived:false");
            }
            if forge == Forge::GitLab {
                assert_eq!(query["order_by"], "star_count");
                assert_eq!(query["with_shared"], "false");
                assert_eq!(query["include_subgroups"], "true");
            }
        }
    }
}

#[tokio::test]
async fn errors_rate_limits_malformed_and_empty_responses_fall_back_to_users() {
    for forge in [Forge::GitHub, Forge::GitLab, Forge::Codeberg] {
        for failure in ["403", "429", "500", "invalid-json", "wrong-shape", "empty"] {
            let failed = || match failure {
                "invalid-json" => Reply::body(200, b"not json".to_vec(), ""),
                "wrong-shape" => Reply::json(json!({"message": "error"})),
                "empty" => Reply::json(payload(forge, json!([]))),
                code => Reply::body(code.parse().unwrap(), Vec::new(), "Retry-After: 3600\r\n"),
            };
            let mut replies = vec![failed()];
            if forge == Forge::GitHub {
                replies.push(Reply::json(json!([])));
            }
            replies.push(Reply::json(json!([repo(forge, "user-project", 5)])));
            let mock = Mock::new(replies);
            let repos = fetch_from_api(&client(), &org(forge), &mock.base, 2)
                .await
                .unwrap();
            assert_eq!(names(&repos), ["user-project"], "{forge:?}: {failure}");
            let paths: Vec<_> = mock
                .requests()
                .iter()
                .map(|r| r.path().to_owned())
                .collect();
            let expected = if forge == Forge::GitHub {
                vec![
                    "/search/repositories",
                    "/orgs/acme/repos",
                    "/users/acme/repos",
                ]
            } else if forge == Forge::GitLab {
                vec!["/groups/acme/projects", "/users/acme/projects"]
            } else {
                vec!["/orgs/acme/repos", "/users/acme/repos"]
            };
            assert_eq!(paths, expected);
        }
    }
}

#[tokio::test]
async fn github_search_rate_limit_falls_back_to_organization_listing() {
    let mock = Mock::new(vec![
        Reply::body(429, Vec::new(), ""),
        Reply::json(json!([repo(Forge::GitHub, "org-project", 10)])),
    ]);
    let repos = fetch_from_api(&client(), &org(Forge::GitHub), &mock.base, 0)
        .await
        .unwrap();
    assert_eq!(names(&repos), ["org-project"]);
    assert_eq!(mock.requests().len(), 2);
}

#[tokio::test]
async fn github_search_stops_after_enough_unique_non_metadata_repositories() {
    for limit in [1, 2] {
        let mut replies = vec![
            Reply::json(payload(
                Forge::GitHub,
                json!([
                    repo(Forge::GitHub, ".github", 100),
                    repo(Forge::GitHub, "best", 90),
                    repo(Forge::GitHub, "best", 90),
                ]),
            ))
            .next("Link: </search/repositories?page=2>; rel=\"next\""),
        ];
        if limit == 2 {
            replies.push(
                Reply::json(payload(
                    Forge::GitHub,
                    json!([repo(Forge::GitHub, "second", 80)]),
                ))
                .next("Link: </search/repositories?page=3>; rel=\"next\""),
            );
        }
        let mock = Mock::new(replies);
        let repos = fetch_from_api(&client(), &org(Forge::GitHub), &mock.base, limit)
            .await
            .unwrap();
        assert_eq!(names(&repos), ["best", "second"][..limit]);
        let requests = mock.requests();
        assert_eq!(requests.len(), limit);
        assert!(requests.iter().all(|r| r.path() == "/search/repositories"));
    }
}

#[tokio::test]
async fn later_page_failures_preserve_discovered_repositories() {
    for forge in [Forge::GitHub, Forge::GitLab, Forge::Codeberg] {
        for failure in ["429", "500", "invalid-json", "wrong-shape"] {
            let failed = match failure {
                "invalid-json" => Reply::body(200, b"not json".to_vec(), ""),
                "wrong-shape" => Reply::json(json!({"message": "error"})),
                code => Reply::body(code.parse().unwrap(), Vec::new(), ""),
            };
            let mock = Mock::new(vec![
                Reply::json(payload(forge, json!([repo(forge, "available", 10)])))
                    .next("Link: </next>; rel=\"next\""),
                failed,
            ]);
            let repos = fetch_from_api(&client(), &org(forge), &mock.base, 2)
                .await
                .unwrap();
            assert_eq!(names(&repos), ["available"], "{forge:?}: {failure}");
            let requests = mock.requests();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[0].path(), requests[1].path());
        }
    }
}

#[tokio::test]
async fn successful_empty_listings_take_precedence_over_failed_account_lookups() {
    for forge in [Forge::GitHub, Forge::GitLab, Forge::Codeberg] {
        for empty_user in [false, true] {
            let mut replies = Vec::new();
            if forge == Forge::GitHub {
                replies.push(Reply::body(429, Vec::new(), ""));
            }
            if empty_user {
                replies.extend([Reply::body(404, Vec::new(), ""), Reply::json(json!([]))]);
            } else {
                replies.extend([Reply::json(json!([])), Reply::body(404, Vec::new(), "")]);
            }
            let mock = Mock::new(replies);
            let error = fetch_from_api(&client(), &org(forge), &mock.base, 0)
                .await
                .unwrap_err();
            assert!(matches!(error, WorldError::NotFound(_)), "{error}");
            assert!(error.to_string().contains(&org(forge).to_string()));
            assert_eq!(
                mock.requests().len(),
                if forge == Forge::GitHub { 3 } else { 2 }
            );
        }
    }
}

#[tokio::test]
async fn empty_accounts_and_exhausted_fallbacks_report_useful_errors() {
    for forge in [Forge::GitHub, Forge::GitLab, Forge::Codeberg] {
        let count = if forge == Forge::GitHub { 3 } else { 2 };
        let mock = Mock::new((0..count).map(|_| Reply::json(json!([]))).collect());
        assert!(matches!(
            fetch_from_api(&client(), &org(forge), &mock.base, 0).await,
            Err(WorldError::NotFound(_))
        ));
        let mock = Mock::new(
            (0..count)
                .map(|_| Reply::body(429, Vec::new(), ""))
                .collect(),
        );
        let error = fetch_from_api(&client(), &org(forge), &mock.base, 0)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("429") && error.contains(forge.host()),
            "{error}"
        );
    }
}

#[tokio::test]
async fn limits_and_metadata_only_accounts_preserve_previous_behavior() {
    for (requested, expected) in [(0, 8), (1, 1), (usize::MAX, 24)] {
        let items: Vec<_> = (0..40)
            .map(|n| repo(Forge::Codeberg, &format!("repo-{n}"), n))
            .collect();
        let mock = Mock::new(vec![Reply::json(json!(items))]);
        let repos = fetch_from_api(&client(), &org(Forge::Codeberg), &mock.base, requested)
            .await
            .unwrap();
        assert_eq!(repos.len(), expected);
        assert_eq!(repos[0].repo_name, "repo-39");
    }
    let mock = Mock::new(vec![Reply::json(payload(
        Forge::GitHub,
        json!([repo(Forge::GitHub, ".github", 10)]),
    ))]);
    let repos = fetch_from_api(&client(), &org(Forge::GitHub), &mock.base, 0)
        .await
        .unwrap();
    assert_eq!(names(&repos), [".github"]);
}

#[tokio::test]
async fn pagination_uses_full_page_fallback_and_has_a_hard_page_cap() {
    let full: Vec<_> = (0..PAGE_SIZE)
        .map(|n| repo(Forge::Codeberg, &format!("repo-{n}"), 1))
        .collect();
    let mock = Mock::new(vec![
        Reply::json(json!(full)),
        Reply::json(json!([repo(Forge::Codeberg, "best", 100)])),
    ]);
    let repos = fetch_from_api(&client(), &org(Forge::Codeberg), &mock.base, 1)
        .await
        .unwrap();
    assert_eq!(names(&repos), ["best"]);
    assert_eq!(mock.requests().len(), 2);

    let mock = Mock::new(
        (0..MAX_PAGES)
            .map(|n| {
                Reply::json(json!([repo(
                    Forge::Codeberg,
                    &format!("repo-{n}"),
                    n as u64
                )]))
                .next("Link: </always-more>; rel=\"next\"")
            })
            .collect(),
    );
    let repos = fetch_from_api(&client(), &org(Forge::Codeberg), &mock.base, 24)
        .await
        .unwrap();
    assert_eq!(repos.len(), MAX_PAGES);
    assert_eq!(mock.requests().len(), MAX_PAGES);
}

#[tokio::test]
async fn oversized_declared_streamed_and_chunked_bodies_are_rejected() {
    let oversized = vec![b' '; MAX_BODY_BYTES as usize + 1];
    let declared = Reply::body(200, oversized.clone(), "");
    let mut streamed = Reply::body(200, oversized.clone(), "");
    streamed.head = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".into();
    let mut chunked = Reply::body(200, Vec::new(), "");
    chunked.head =
        "HTTP/1.1 200 OK\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n".into();
    chunked.body = format!("{:x}\r\n", oversized.len()).into_bytes();
    chunked.body.extend_from_slice(&oversized);
    chunked.body.extend_from_slice(b"\r\n0\r\n\r\n");
    for reply in [declared, streamed, chunked] {
        let mock = Mock::new(vec![reply]);
        let error = fetch_json(&client(), &mock.base, &[])
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("too large"), "{error}");
    }
    let mut at_limit = vec![b' '; MAX_BODY_BYTES as usize];
    at_limit[..2].copy_from_slice(b"[]");
    let mock = Mock::new(vec![Reply::body(200, at_limit, "")]);
    assert_eq!(
        fetch_json(&client(), &mock.base, &[]).await.unwrap().0,
        json!([])
    );
}

#[tokio::test]
async fn request_deadline_covers_headers_stalled_bodies_and_slow_streams() {
    for delay in ["headers", "body", "trickle"] {
        let mut reply = Reply::json(json!([]));
        match delay {
            "headers" => reply.header_delay = Duration::from_millis(500),
            "body" => reply.body_delay = Duration::from_millis(500),
            _ => {
                // Each byte arrives within the timeout; only a total deadline rejects this.
                reply = Reply::body(200, b"[          ]".to_vec(), "");
                reply.body_interval = Duration::from_millis(40);
            }
        }
        let mock = Mock::new(vec![reply]);
        let client = client_builder(Duration::from_millis(100))
            .no_proxy()
            .build()
            .unwrap();
        let error = fetch_json(&client, &mock.base, &[]).await.unwrap_err();
        assert!(error.to_string().contains("timed out"), "{error}");
        assert_eq!(mock.requests().len(), 1);
    }
}
