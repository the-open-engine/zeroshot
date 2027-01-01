use super::super::fixtures::{TempRoot, direct_target, hosted_target, temp_root};
use super::runtime_lanes::RecordingTarget;
use super::*;
use openengine_cluster_protocol::RunProfileScope;
use serde_json::Value;
use uuid::Uuid;
use zeroshot_engine::native_v2_cli::{ManagementRequest as Request, SavedEnvironment};

const DISCOVERY: &str = "/.well-known/zeroshot-native-v2";
const RUNNERS: &str = "/api/v1/registered-targets";
const USER: &str = "/native-v2/workspaces/user/environments";
const ORG: &str = "/native-v2/workspaces/org/environments";

async fn signed_in(
    root: &TempRoot,
    server: &RecordingTarget,
) -> (TargetHttpControlAuthority, TargetRecord) {
    let target = hosted_target("prod", server.origin.clone());
    let (store, authority) = test_authority(root);
    store.set(&target.id, "refresh-0").await.unwrap();
    (authority, target)
}

async fn server(
    route: impl Fn(&CapturedHttpRequest) -> (&'static str, String) + Send + 'static,
) -> RecordingTarget {
    RecordingTarget::spawn(move |request, origin, tokens| match request.path.as_str() {
        DISCOVERY => {
            let mut wire: Value = serde_json::from_str(&hosted_discovery(origin)).unwrap();
            wire["extensions"]["runner_management"] =
                json!({"kind":"openengine.runner-management/v1"});
            wire["extensions"]["environment_management"] =
                json!({"kind":"openengine.environment-management/v1"});
            ("200 OK", wire.to_string())
        }
        "/oauth/metadata" | "/oauth/token" | "/session" => {
            let address = origin.trim_start_matches("http://").parse().unwrap();
            (
                "200 OK",
                authority_response(request, origin, address, tokens),
            )
        }
        _ => route(request),
    })
    .await
}

#[tokio::test]
async fn management_requires_a_human_and_the_exact_extension_before_login() {
    let root = temp_root();
    let server = RecordingTarget::spawn(|request, origin, _| {
        assert_eq!(request.path, DISCOVERY);
        let mut body: Value = serde_json::from_str(&hosted_discovery(origin)).unwrap();
        body["extensions"]["runner_management"] = json!({"kind":"openengine.runner-management/v2"});
        body["extensions"]["run_environments"] = json!({"kind":"openengine.run-environments/v1"});
        ("200 OK", body.to_string())
    })
    .await;
    let (_, authority) = test_authority(&root);
    let record = hosted_target("prod", server.origin.clone());
    let key = authority.clone().with_machine_key("fake-key", None);
    for (client, target, request, expected) in [
        (
            &key,
            record.clone(),
            Request::Runners,
            "human login required",
        ),
        (
            &authority,
            direct_target(server.origin.clone()),
            Request::Runners,
            "hosted target",
        ),
        (
            &authority,
            record.clone(),
            Request::Runners,
            "runner management",
        ),
        (
            &authority,
            record,
            Request::Environments(RunProfileScope::User),
            "environment management",
        ),
    ] {
        let rejection = client.management(&target, request).await.err().unwrap();
        assert!(rejection.to_string().contains(expected), "{rejection}");
    }
    let requests = server.stop();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|req| req.authorization.is_none()));
}

#[tokio::test]
async fn runner_management_uses_controller_credentials_and_keeps_null_settings() {
    let root = temp_root();
    let server = server(|req| match (req.method.as_str(), req.path.as_str()) {
        ("GET", RUNNERS) => (
            "200 OK",
            json!({"enabled":false,"targets":[],"unresolved":[]}).to_string(),
        ),
        ("POST", RUNNERS) => ("200 OK", json!({"enrollmentCode":"once"}).to_string()),
        ("POST", p) if p.ends_with("/rotate") => {
            ("200 OK", json!({"enrollmentCode":"next"}).to_string())
        }
        _ => ("204 No Content", String::new()),
    })
    .await;
    let (authority, record) = signed_in(&root, &server).await;
    let id = Uuid::now_v7();
    let run = Uuid::now_v7();
    let body = json!({"name":"Office", "scope":"personal"});
    for (action, expected) in [
        (
            Request::Runners,
            json!({"enabled":false,"targets":[],"unresolved":[]}),
        ),
        (
            Request::Register(body.clone()),
            json!({"enrollmentCode":"once"}),
        ),
        (Request::Rotate(id), json!({"enrollmentCode":"next"})),
        (Request::SetRunner { id, hours: None }, Value::Null),
        (Request::Revoke(id), Value::Null),
        (Request::Resolve { target: id, run }, Value::Null),
    ] {
        let result = authority.management(&record, action).await.unwrap();
        assert_eq!(result.origin, server.origin);
        assert_eq!(result.body, expected);
    }
    let requests = server.stop();
    let commands: Vec<_> = requests
        .iter()
        .filter(|r| r.path.starts_with(RUNNERS))
        .collect();
    assert_eq!(commands.len(), 6);
    assert!(
        commands
            .iter()
            .all(|r| r.authorization.as_deref() == Some("Bearer access-1"))
    );
    assert_eq!(commands[1].body, body.to_string());
    for (request, suffix) in commands[2..]
        .iter()
        .zip(["rotate", "settings", "revoke", "lost"])
    {
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, format!("{RUNNERS}/{id}/{suffix}"));
    }
    assert_eq!(
        commands[3].body,
        json!({"lostRunTimeoutHours":null}).to_string()
    );
    assert_eq!(
        commands[5].body,
        json!({"runId":run.to_string(),"confirmed":true}).to_string()
    );
}

#[tokio::test]
async fn environment_reads_are_typed_and_writes_bind_workspace_and_revision() {
    let root = temp_root();
    let server = server(|r| match r.path.as_str() {
        "/native-v2/workspaces/org/bootstrap" => (
            "200 OK",
            json!({"workspace":{"id":"current-org"}}).to_string(),
        ),
        USER => (
            "200 OK",
            json!({"environments":[],"data":"x".repeat(70000)}).to_string(),
        ),
        _ => ("200 OK", "{}".to_string()),
    })
    .await;
    let (authority, record) = signed_in(&root, &server).await;
    let id = Uuid::now_v7();
    let revision = Uuid::now_v7();
    let environment: SavedEnvironment = format!("org:{id}").parse().unwrap();
    let body = json!({"repositoryFormat":"typed","expectedRevision":revision.to_string()});
    for action in [
        Request::Environments(RunProfileScope::User),
        Request::Environment(environment.clone()),
        Request::SaveEnvironment {
            scope: RunProfileScope::Org,
            body: body.clone(),
        },
        Request::RemoveEnvironment {
            environment,
            revision,
        },
    ] {
        authority.management(&record, action).await.unwrap();
    }
    let requests = server.stop();
    let ops: Vec<_> = requests
        .iter()
        .filter(|r| r.path.starts_with("/native-v2/workspaces/"))
        .collect();
    assert_eq!(ops.len(), 6);
    assert!(
        ops.iter()
            .all(|r| r.authorization.as_deref() == Some("Bearer access-1"))
    );
    assert_eq!(ops[0].path, USER);
    assert_eq!(ops[1].path, format!("{ORG}/{id}"));
    for r in &ops[..2] {
        assert_eq!(r.method, "GET");
        assert_eq!(r.repository_format.as_deref(), Some("typed"));
    }
    for index in [2, 4] {
        assert_eq!(ops[index].method, "GET");
        assert_eq!(ops[index].path, "/native-v2/workspaces/org/bootstrap");
        assert_eq!(ops[index + 1].workspace.as_deref(), Some("current-org"));
    }
    assert_eq!(ops[3].method, "POST");
    assert_eq!(ops[3].path, ORG);
    assert_eq!(ops[3].body, body.to_string());
    assert_eq!(ops[5].method, "DELETE");
    assert_eq!(ops[5].path, format!("{ORG}/{id}"));
    assert_eq!(
        ops[5].body,
        json!({"expectedRevision":revision.to_string()}).to_string()
    );
}

#[tokio::test]
async fn management_rejects_malformed_bootstrap_and_redacts_conflicts_without_replaying() {
    let root = temp_root();
    let server = server(|r| match r.path.as_str() {
        "/native-v2/workspaces/user/bootstrap" => (
            "200 OK",
            json!({"workspace":{"id":"bad\nheader"}}).to_string(),
        ),
        _ => (
            "409 Conflict",
            json!({"code":"target_attempt_changed","message":"access-1"}).to_string(),
        ),
    })
    .await;
    let (authority, record) = signed_in(&root, &server).await;
    let save = Request::SaveEnvironment {
        scope: RunProfileScope::User,
        body: json!({}),
    };
    assert!(authority.management(&record, save).await.is_err());
    let lost = Request::Resolve {
        target: Uuid::now_v7(),
        run: Uuid::now_v7(),
    };
    let error = authority.management(&record, lost).await.err().unwrap();
    assert!(format!("{error:?}").contains("target_attempt_changed"));
    assert!(!format!("{error:?}").contains("access-1"));
    let requests = server.stop();
    assert!(!requests.iter().any(|r| r.path == USER));
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.path.ends_with("/lost"))
            .count(),
        1
    );
}

#[tokio::test]
async fn enrollment_never_replays_a_lost_response_or_follows_a_redirect() {
    let root = temp_root();
    let server = server(|request| match request.path.as_str() {
        RUNNERS => ("", String::new()), // The connection drops after the request arrives.
        path if path.ends_with("/rotate") => (
            "307 Temporary Redirect\r\nLocation: /other-route",
            String::new(),
        ),
        _ => ("200 OK", "{}".to_owned()),
    })
    .await;
    let (authority, record) = signed_in(&root, &server).await;
    for request in [
        Request::Register(json!({"name":"Office", "scope":"personal"})),
        Request::Rotate(Uuid::now_v7()),
    ] {
        assert!(authority.management(&record, request).await.is_err());
    }
    let requests = server.stop();
    assert_eq!(requests.iter().filter(|r| r.path == RUNNERS).count(), 1);
    assert!(!requests.iter().any(|r| r.path == "/other-route"));
}
