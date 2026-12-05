//! The run-history transport against scripted targets: logical timeline reads with a machine
//! key, problem replies, and the failures it reports without target detail.

use openengine_cluster_protocol::{
    Cursor, RUN_HISTORY_KIND, RUN_HISTORY_TIMELINE_KIND, RUN_LAUNCH_NAMES_KIND, RunId,
    TargetAuthentication, TargetDiscoveryDocument,
};
use openengine_cluster_testkit::assertions::AssertValue;
use zeroshot_engine::profile_ui::{RunHistoryRequest, RunHistoryTransport, RunHistoryTransportError};

use super::super::fixtures::{TempRoot, direct_target, hosted_target, temp_root, test_http_authority};
use super::*;

const API_KEY: &str = "history-machine-secret";
const RUN: &str = "018f5e78-7f95-7c22-8d98-3f15af20c991";
const PART: &str = "018f5e79-0c1d-7a42-9b3e-5d2c8e4f6a10";
const DISCOVERY_PATH: &str = "/.well-known/zeroshot-native-v2";

/// The reply to one connection; `None` reads the request and hangs up without replying.
type Reply = Option<(&'static str, String)>;

fn ok(body: String) -> Reply {
    Some(("200 OK", body))
}

/// Answers one connection per scripted reply, in order, and returns what was asked.
async fn serve(listener: TcpListener, replies: Vec<Reply>) -> Vec<CapturedHttpRequest> {
    let mut captured = Vec::new();
    for reply in replies {
        let (mut stream, _) = listener.accept().await.assert_value();
        let request = read_http_request(&mut stream).await;
        if let Some((status, body)) = reply {
            write_http_response_with_status(&mut stream, status, &body).await;
        }
        captured.push(request);
    }
    captured
}

fn paths(requests: &[CapturedHttpRequest]) -> Vec<&str> {
    requests
        .iter()
        .map(|request| request.path.as_str())
        .collect()
}

/// A hosted target that serves the logical timeline next to its physical history and accepts
/// launch names on definitions.
fn hosted_timeline_discovery(origin: &str) -> String {
    let mut discovery: serde_json::Value =
        serde_json::from_str(&hosted_discovery(origin)).assert_value();
    discovery["extensions"]["run_history_timeline"] = json!({
        "kind": RUN_HISTORY_TIMELINE_KIND,
        "baseUrl": origin,
        "routeTemplates": {
            "list": "/logical/runs{?after}",
            "detail": "/logical/runs/{run_id}",
            "page": "/logical/runs/{run_id}/timeline{?after}"
        }
    });
    discovery["extensions"]["run_launch_names"] = json!({"kind": RUN_LAUNCH_NAMES_KIND});
    discovery.to_string()
}

/// A direct target with physical history only.
fn direct_discovery(origin: &str) -> String {
    let mut discovery =
        serde_json::to_value(TargetDiscoveryDocument::direct(TargetAuthentication::None))
            .assert_value();
    discovery["extensions"]["run_history"] = json!({
        "kind": RUN_HISTORY_KIND,
        "baseUrl": origin,
        "routeTemplates": {
            "list": "/direct-history{?after}",
            "detail": "/direct-history/{run_id}",
            "page": "/direct-history/{run_id}/page{?after}"
        }
    });
    discovery.to_string()
}

fn machine_transport(root: &TempRoot, origin: String) -> TargetRunHistoryTransport {
    let authority = test_http_authority(root.path("refresh-locks")).with_machine_key(API_KEY, None);
    TargetRunHistoryTransport::new(authority, hosted_target("prod", origin)).assert_value()
}

/// A hosted target without a machine key and without a stored sign-in.
fn hosted_transport(root: &TempRoot, origin: String) -> TargetRunHistoryTransport {
    TargetRunHistoryTransport::new(
        test_http_authority(root.path("refresh-locks")),
        hosted_target("prod", origin),
    )
    .assert_value()
}

fn direct_transport(root: &TempRoot, origin: String) -> TargetRunHistoryTransport {
    TargetRunHistoryTransport::new(
        test_http_authority(root.path("refresh-locks")),
        direct_target(origin),
    )
    .assert_value()
}

#[tokio::test]
async fn machine_key_reads_the_logical_timeline_and_physical_part_definitions() {
    let root = temp_root();
    let (listener, _, origin) = bind_target_authority().await;
    let mut replies = vec![ok(hosted_timeline_discovery(&origin))];
    replies.extend((0..4).map(|_| ok(json!({}).to_string())));
    let server = tokio::spawn(serve(listener, replies));
    let transport = machine_transport(&root, origin);

    assert_eq!(transport.canonical().await, Ok(true));
    let run = RunId::new(RUN);
    for request in [
        RunHistoryRequest::TimelinePage {
            id: run.clone(),
            after: None,
        },
        RunHistoryRequest::TimelinePage {
            id: run.clone(),
            after: Some(Cursor::new(format!("{PART}@v2:7"))),
        },
        RunHistoryRequest::PartDetail {
            id: RunId::new(PART),
        },
        RunHistoryRequest::detail(run),
    ] {
        transport.get(request).await.assert_value();
    }

    let requests = server.await.assert_value();
    assert_eq!(
        paths(&requests),
        [
            DISCOVERY_PATH.to_owned(),
            format!("/logical/runs/{RUN}/timeline"),
            format!("/logical/runs/{RUN}/timeline?after={PART}%40v2%3A7"),
            format!("/native-v2/workspaces/user/runs/{PART}"),
            format!("/logical/runs/{RUN}"),
        ]
    );
    let authorization = format!("Bearer {API_KEY}");
    assert!(
        requests[1..]
            .iter()
            .all(|request| request.authorization.as_deref() == Some(authorization.as_str()))
    );
    // Launch names are asked for with definitions, never with pages.
    assert_eq!(
        requests
            .iter()
            .map(|request| request.launch_names.as_deref())
            .collect::<Vec<_>>(),
        [
            None,
            None,
            None,
            Some(RUN_LAUNCH_NAMES_KIND),
            Some(RUN_LAUNCH_NAMES_KIND)
        ]
    );
}

#[tokio::test]
async fn machine_key_problem_replies_must_be_json_while_keyless_replies_pass_through() {
    let root = temp_root();
    let (listener, _, origin) = bind_target_authority().await;
    let problem = json!({
        "code": "unauthorized",
        "message": format!("Invalid credential {API_KEY}"),
        "details": {"echo": API_KEY}
    });
    let server = tokio::spawn(serve(
        listener,
        vec![
            ok(hosted_timeline_discovery(&origin)),
            Some(("401 Unauthorized", problem.to_string())),
            Some(("502 Bad Gateway", "upstream failure".to_owned())),
        ],
    ));
    let transport = machine_transport(&root, origin);
    // A JSON problem can be cleaned of the key and is handed on.
    transport
        .get(RunHistoryRequest::list(None))
        .await
        .assert_value();
    // Any other problem body might echo the key and is withheld.
    assert_eq!(
        transport
            .get(RunHistoryRequest::list(None))
            .await
            .err()
            .assert_value(),
        RunHistoryTransportError::Unavailable
    );
    assert_eq!(
        paths(&server.await.assert_value()),
        [DISCOVERY_PATH, "/logical/runs", "/logical/runs"]
    );

    // Without a machine key there is nothing to clean: the same reply is handed on as it is.
    let (listener, _, origin) = bind_target_authority().await;
    let server = tokio::spawn(serve(
        listener,
        vec![
            ok(direct_discovery(&origin)),
            Some(("502 Bad Gateway", "upstream failure".to_owned())),
        ],
    ));
    let transport = direct_transport(&root, origin);
    transport
        .get(RunHistoryRequest::list(None))
        .await
        .assert_value();
    assert_eq!(
        paths(&server.await.assert_value()),
        [DISCOVERY_PATH, "/direct-history"]
    );
}

#[tokio::test]
async fn physical_only_targets_serve_no_timeline_and_a_lost_connection_is_unavailable() {
    let root = temp_root();
    let (listener, _, origin) = bind_target_authority().await;
    let server = tokio::spawn(serve(listener, vec![ok(direct_discovery(&origin)), None]));
    let transport = direct_transport(&root, origin);

    assert_eq!(transport.canonical().await, Ok(false));
    // Refused from the discovered capability alone: no request reaches the target.
    assert_eq!(
        transport
            .get(RunHistoryRequest::TimelinePage {
                id: RunId::new(RUN),
                after: None,
            })
            .await
            .err()
            .assert_value(),
        RunHistoryTransportError::Incompatible
    );
    // The target hangs up on the next request without replying.
    assert_eq!(
        transport
            .get(RunHistoryRequest::list(None))
            .await
            .err()
            .assert_value(),
        RunHistoryTransportError::Unavailable
    );
    assert_eq!(
        paths(&server.await.assert_value()),
        [DISCOVERY_PATH, "/direct-history"]
    );
}

#[tokio::test]
async fn a_failed_discovery_is_unavailable_and_is_read_again_on_the_next_request() {
    let root = temp_root();
    let (listener, _, origin) = bind_target_authority().await;
    let server = tokio::spawn(serve(listener, vec![None, ok(direct_discovery(&origin))]));
    let transport = direct_transport(&root, origin);
    assert_eq!(
        transport.canonical().await,
        Err(RunHistoryTransportError::Unavailable)
    );
    assert_eq!(transport.canonical().await, Ok(false));
    assert_eq!(
        paths(&server.await.assert_value()),
        [DISCOVERY_PATH, DISCOVERY_PATH]
    );
}

#[tokio::test]
async fn a_machine_key_is_refused_for_a_direct_target() {
    let root = temp_root();
    let (listener, _, origin) = bind_target_authority().await;
    let server = tokio::spawn(serve(listener, vec![ok(direct_discovery(&origin))]));
    let authority = test_http_authority(root.path("refresh-locks")).with_machine_key(API_KEY, None);
    let transport = TargetRunHistoryTransport::new(authority, direct_target(origin)).assert_value();
    assert_eq!(
        transport.canonical().await,
        Err(RunHistoryTransportError::Incompatible)
    );
    let requests = server.await.assert_value();
    assert_eq!(paths(&requests), [DISCOVERY_PATH]);
    assert!(requests[0].authorization.is_none());
}

#[tokio::test]
async fn a_hosted_target_without_usable_sign_in_is_unavailable_before_any_history_request() {
    // The sign-in metadata cannot be read: the target hangs up.
    let root = temp_root();
    let (listener, _, origin) = bind_target_authority().await;
    let server = tokio::spawn(serve(
        listener,
        vec![ok(hosted_timeline_discovery(&origin)), None],
    ));
    let transport = hosted_transport(&root, origin);
    assert_eq!(
        transport.canonical().await,
        Err(RunHistoryTransportError::Unavailable)
    );
    assert_eq!(
        paths(&server.await.assert_value()),
        [DISCOVERY_PATH, "/oauth/metadata"]
    );

    // The metadata is fine but nobody signed in to this target.
    let (listener, _, origin) = bind_target_authority().await;
    let server = tokio::spawn(serve(
        listener,
        vec![
            ok(hosted_timeline_discovery(&origin)),
            ok(oauth_metadata(&origin)),
        ],
    ));
    let transport = hosted_transport(&root, origin);
    assert_eq!(transport.canonical().await, Ok(true));
    assert_eq!(
        transport
            .get(RunHistoryRequest::list(None))
            .await
            .err()
            .assert_value(),
        RunHistoryTransportError::Unavailable
    );
    assert_eq!(
        paths(&server.await.assert_value()),
        [DISCOVERY_PATH, "/oauth/metadata"]
    );
}

#[tokio::test]
async fn a_discovery_that_contradicts_the_registered_access_is_incompatible() {
    let root = temp_root();
    // A target registered as direct answers as a hosted one.
    let (listener, _, origin) = bind_target_authority().await;
    let server = tokio::spawn(serve(
        listener,
        vec![ok(hosted_timeline_discovery(&origin))],
    ));
    assert_eq!(
        direct_transport(&root, origin).canonical().await,
        Err(RunHistoryTransportError::Incompatible)
    );
    assert_eq!(paths(&server.await.assert_value()), [DISCOVERY_PATH]);

    // A target registered as hosted answers as a direct one.
    let (listener, _, origin) = bind_target_authority().await;
    let server = tokio::spawn(serve(listener, vec![ok(direct_discovery(&origin))]));
    assert_eq!(
        hosted_transport(&root, origin).canonical().await,
        Err(RunHistoryTransportError::Incompatible)
    );
    assert_eq!(paths(&server.await.assert_value()), [DISCOVERY_PATH]);
}
