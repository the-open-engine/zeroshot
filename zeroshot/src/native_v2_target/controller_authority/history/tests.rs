use std::path::PathBuf;
use std::sync::Arc;

use openengine_cluster_protocol::{
    Cursor, RUN_HISTORY_KIND, RUN_HISTORY_TIMELINE_KIND, RunId, TargetDiscoveryExtensions,
    TargetRunHistoryDiscovery, TargetRunHistoryRoutes,
};
use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

use super::super::credentials::test_support::{MemoryCredentialStore, MemoryDeviceCodeNotifier};
use super::*;

fn descriptor() -> RunHistoryDescriptor {
    let origin = reqwest::Url::parse("https://target.example").assert_value();
    let extensions = TargetDiscoveryExtensions {
        run_history: Some(TargetRunHistoryDiscovery {
            kind: RUN_HISTORY_KIND.to_owned(),
            base_url: "https://target.example/api".to_owned(),
            route_templates: TargetRunHistoryRoutes {
                list: "/runs{?after}".to_owned(),
                detail: "/runs/{run_id}".to_owned(),
                page: "/runs/{run_id}/page{?after}".to_owned(),
            },
        }),
        ..TargetDiscoveryExtensions::default()
    };
    build_run_history_descriptor(&origin, &extensions).assert_value()
}

fn authority() -> TargetHttpControlAuthority {
    TargetHttpControlAuthority::with_dependencies(
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(MemoryDeviceCodeNotifier::default()),
        PathBuf::from("unused-history-refresh-locks"),
    )
}

fn target(origin: &str) -> TargetRecord {
    TargetRecord {
        id: "11111111-1111-4111-8111-111111111111".to_owned(),
        name: "history".to_owned(),
        origin: origin.to_owned(),
        access: TargetAccess::Direct,
    }
}

#[test]
fn request_urls_preserve_the_exact_discovered_routes() {
    let descriptor = descriptor();
    let id = RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c991");
    let cases = [
        (
            RunHistoryRequest::list(None),
            "https://target.example/api/runs",
        ),
        (
            RunHistoryRequest::list(Some(id.clone())),
            "https://target.example/api/runs?after=018f5e78-7f95-7c22-8d98-3f15af20c991",
        ),
        (
            RunHistoryRequest::detail(id.clone()),
            "https://target.example/api/runs/018f5e78-7f95-7c22-8d98-3f15af20c991",
        ),
        (
            RunHistoryRequest::page(id, Cursor::new("v2:18446744073709551615")),
            concat!(
                "https://target.example/api/runs/",
                "018f5e78-7f95-7c22-8d98-3f15af20c991/page?after=",
                "v2%3A18446744073709551615"
            ),
        ),
    ];
    for (request, expected) in cases {
        assert_eq!(
            TargetRunHistoryTransport::request_url(&descriptor, &request)
                .assert_value()
                .as_str(),
            expected
        );
    }
}

#[test]
fn request_urls_reject_noncanonical_ids_and_malformed_cursors() {
    let descriptor = descriptor();
    let valid_id = RunId::new("018f5e78-7f95-7c22-8d98-3f15af20c991");
    let invalid_id = RunId::new("run-history");
    let mut invalid = vec![
        RunHistoryRequest::list(Some(invalid_id.clone())),
        RunHistoryRequest::detail(invalid_id.clone()),
        RunHistoryRequest::page(invalid_id, Cursor::new("v2:0")),
    ];
    invalid.extend(
        ["v1:1", "v2:", "v2:-1", "v2: 1", "v2:18446744073709551616"]
            .into_iter()
            .map(|cursor| RunHistoryRequest::page(valid_id.clone(), Cursor::new(cursor))),
    );
    for request in invalid {
        assert_eq!(
            TargetRunHistoryTransport::request_url(&descriptor, &request).assert_error(),
            RunHistoryTransportError::Incompatible
        );
    }
    for cursor in ["v2:0", "v2:18446744073709551615"] {
        assert!(valid_cursor(&Cursor::new(cursor)));
    }
}

#[tokio::test]
async fn construction_and_direct_access_fail_closed_without_external_effects() {
    assert!(TargetRunHistoryTransport::new(authority(), target("not a URL")).is_err());

    let transport =
        TargetRunHistoryTransport::new(authority(), target("http://127.0.0.1:8080")).assert_value();
    let state = HistoryDescriptor {
        routes: descriptor(),
        hosted: None,
    };
    assert!(transport.access(&state).await.assert_value().is_none());

    let source = TargetAuthorityError::new("private target detail");
    assert_eq!(incompatible(source), RunHistoryTransportError::Incompatible);
    assert_eq!(
        unavailable(TargetAuthorityError::new("private target detail")),
        RunHistoryTransportError::Unavailable
    );
}

const RUN: &str = "018f5e78-7f95-7c22-8d98-3f15af20c991";
const PART: &str = "018f5e79-0c1d-7a42-9b3e-5d2c8e4f6a10";

/// A target that serves the logical timeline under `/logical`, with or without the physical
/// history that part definitions are read from.
fn timeline_descriptor(physical: bool) -> RunHistoryDescriptor {
    let origin = reqwest::Url::parse("https://target.example").assert_value();
    let extensions = TargetDiscoveryExtensions {
        run_history: physical.then(|| TargetRunHistoryDiscovery {
            kind: RUN_HISTORY_KIND.to_owned(),
            base_url: "https://target.example/api".to_owned(),
            route_templates: TargetRunHistoryRoutes {
                list: "/runs{?after}".to_owned(),
                detail: "/runs/{run_id}".to_owned(),
                page: "/runs/{run_id}/page{?after}".to_owned(),
            },
        }),
        run_history_timeline: Some(TargetRunHistoryDiscovery {
            kind: RUN_HISTORY_TIMELINE_KIND.to_owned(),
            base_url: "https://target.example/logical".to_owned(),
            route_templates: TargetRunHistoryRoutes {
                list: "/runs{?after}".to_owned(),
                detail: "/runs/{run_id}".to_owned(),
                page: "/runs/{run_id}/timeline{?after}".to_owned(),
            },
        }),
        ..TargetDiscoveryExtensions::default()
    };
    build_run_history_descriptor(&origin, &extensions).assert_value()
}

fn timeline_page(after: Option<&str>) -> RunHistoryRequest {
    RunHistoryRequest::TimelinePage {
        id: RunId::new(RUN),
        after: after.map(Cursor::new),
    }
}

#[test]
fn timeline_request_urls_use_the_logical_page_and_the_physical_part_definition() {
    let descriptor = timeline_descriptor(true);
    let scoped = format!("{PART}@v2:7");
    let cases = [
        (
            timeline_page(None),
            format!("https://target.example/logical/runs/{RUN}/timeline"),
        ),
        (
            timeline_page(Some("v2:7")),
            format!("https://target.example/logical/runs/{RUN}/timeline?after=v2%3A7"),
        ),
        (
            timeline_page(Some(&scoped)),
            format!("https://target.example/logical/runs/{RUN}/timeline?after={PART}%40v2%3A7"),
        ),
        (
            RunHistoryRequest::PartDetail {
                id: RunId::new(PART),
            },
            format!("https://target.example/api/runs/{PART}"),
        ),
        (
            RunHistoryRequest::detail(RunId::new(RUN)),
            format!("https://target.example/logical/runs/{RUN}"),
        ),
    ];
    for (request, expected) in cases {
        assert_eq!(
            TargetRunHistoryTransport::request_url(&descriptor, &request)
                .assert_value()
                .as_str(),
            expected
        );
    }
}

#[test]
fn timeline_request_urls_reject_noncanonical_ids_and_malformed_cursors() {
    let descriptor = timeline_descriptor(true);
    let invalid_id = RunId::new("run-history");
    let mut invalid = vec![
        RunHistoryRequest::PartDetail {
            id: invalid_id.clone(),
        },
        RunHistoryRequest::TimelinePage {
            id: invalid_id,
            after: None,
        },
    ];
    let malformed = [
        String::new(),
        "v1:1".to_owned(),
        "v2:".to_owned(),
        "v2:-1".to_owned(),
        format!("{PART}@v1:1"),
        format!("{PART}@v2:"),
        format!("{PART}@"),
        format!("v2:1@{PART}"),
    ];
    for cursor in &malformed {
        assert!(!valid_run_cursor(&Cursor::new(cursor.as_str())), "{cursor}");
        invalid.push(timeline_page(Some(cursor)));
    }
    for request in invalid {
        assert_eq!(
            TargetRunHistoryTransport::request_url(&descriptor, &request).assert_error(),
            RunHistoryTransportError::Incompatible
        );
    }
    for cursor in [
        "v2:0".to_owned(),
        format!("{PART}@v2:0"),
        format!("{PART}@v2:18446744073709551615"),
    ] {
        assert!(valid_run_cursor(&Cursor::new(cursor.as_str())), "{cursor}");
    }
}

#[test]
fn timeline_pages_and_part_definitions_need_their_own_capability() {
    // A target with physical history only serves no logical page.
    assert_eq!(
        TargetRunHistoryTransport::request_url(&descriptor(), &timeline_page(None)).assert_error(),
        RunHistoryTransportError::Incompatible
    );
    // A target with the timeline only serves no part definition, but still serves pages.
    let timeline_only = timeline_descriptor(false);
    assert_eq!(
        TargetRunHistoryTransport::request_url(
            &timeline_only,
            &RunHistoryRequest::PartDetail {
                id: RunId::new(PART),
            },
        )
        .assert_error(),
        RunHistoryTransportError::Incompatible
    );
    assert_eq!(
        TargetRunHistoryTransport::request_url(&timeline_only, &timeline_page(Some("v2:3")))
            .assert_value()
            .as_str(),
        format!("https://target.example/logical/runs/{RUN}/timeline?after=v2%3A3")
    );
}
