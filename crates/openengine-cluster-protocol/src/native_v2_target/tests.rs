use openengine_cluster_testkit::assertions::AssertValue;

use super::*;

#[test]
fn comment_capability_is_a_frozen_marker_and_task_resolution_owns_its_route() {
    let document = TargetDiscoveryDocument::direct(TargetAuthentication::None)
        .with_comment_delivery()
        .with_task_resolution();
    assert!(!document.extensions.is_empty());
    let mut value = serde_json::to_value(document).assert_value();
    assert_eq!(
        value["extensions"]["comment_delivery"],
        serde_json::json!({"kind":COMMENT_DELIVERY_KIND})
    );
    assert_eq!(
        value["extensions"]["task_resolution"],
        serde_json::json!({"kind":TASK_RESOLUTION_KIND,"resolve":TARGET_TASK_RESOLUTION_PATH})
    );
    value["extensions"]["future"] = serde_json::json!({"arbitrary":true});
    serde_json::from_value::<TargetDiscoveryDocument>(value.clone()).assert_value();
    value["extensions"]["comment_delivery"]["resolve"] = serde_json::json!("/unexpected");
    assert!(serde_json::from_value::<TargetDiscoveryDocument>(value).is_err());
}

#[test]
fn supported_non_hosted_target_discovery_advertises_workspace_recovery() {
    let direct =
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_workspace_recovery();
    assert_eq!(
        direct
            .extensions
            .workspace_recovery
            .as_ref()
            .map(|capability| capability.kind.as_str()),
        Some(WORKSPACE_RECOVERY_KIND)
    );
    assert!(
        TargetDiscoveryDocument::direct(TargetAuthentication::PrivateCapability)
            .with_workspace_recovery()
            .extensions
            .workspace_recovery
            .is_some()
    );
    for authentication in [
        TargetAuthentication::None,
        TargetAuthentication::PrivateCapability,
    ] {
        assert!(
            TargetDiscoveryDocument::direct(authentication)
                .extensions
                .workspace_recovery
                .is_none()
        );
    }
    assert!(
        TargetDiscoveryDocument::direct(TargetAuthentication::HostedOauth)
            .with_workspace_recovery()
            .extensions
            .workspace_recovery
            .is_none()
    );
}

#[test]
fn every_authentication_mode_can_advertise_node_runtime_lanes() {
    assert_eq!(NODE_RUNTIME_LANES_KIND, "openengine.node-runtime-lanes/v1");
    for authentication in [
        TargetAuthentication::None,
        TargetAuthentication::PrivateCapability,
        TargetAuthentication::HostedOauth,
    ] {
        let direct = TargetDiscoveryDocument::direct(authentication);
        assert!(direct.extensions.node_runtime_lanes.is_none());

        let document = direct.with_node_runtime_lanes();
        assert_eq!(
            document
                .extensions
                .node_runtime_lanes
                .as_ref()
                .map(|capability| capability.kind.as_str()),
            Some(NODE_RUNTIME_LANES_KIND)
        );
        let value = serde_json::to_value(&document).assert_value();
        assert_eq!(
            value["extensions"]["node_runtime_lanes"],
            serde_json::json!({ "kind": "openengine.node-runtime-lanes/v1" })
        );
        assert_eq!(
            serde_json::from_value::<TargetDiscoveryDocument>(value).assert_value(),
            document
        );
    }
}

#[test]
fn discovery_serialized_without_node_runtime_lanes_reads_back_without_the_marker() {
    for document in [
        TargetDiscoveryDocument::direct(TargetAuthentication::None),
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_workspace_recovery(),
    ] {
        let value = serde_json::to_value(&document).assert_value();
        assert!(value.pointer("/extensions/node_runtime_lanes").is_none());
        let decoded = serde_json::from_value::<TargetDiscoveryDocument>(value).assert_value();
        assert!(decoded.extensions.node_runtime_lanes.is_none());
        assert_eq!(decoded, document);
    }
}

#[test]
fn discovery_ignores_unknown_extension_keys_but_rejects_extra_marker_fields() {
    let mut wire =
        serde_json::to_value(TargetDiscoveryDocument::direct(TargetAuthentication::None))
            .assert_value();
    wire["extensions"] = serde_json::json!({
        "future_capability": {"kind": "openengine.future/v1", "detail": true},
        "node_runtime_lanes": {"kind": "openengine.node-runtime-lanes/v2"}
    });
    let decoded = serde_json::from_value::<TargetDiscoveryDocument>(wire.clone()).assert_value();
    assert_eq!(
        decoded
            .extensions
            .node_runtime_lanes
            .as_ref()
            .map(|marker| marker.kind.as_str()),
        Some("openengine.node-runtime-lanes/v2")
    );

    wire["extensions"]["node_runtime_lanes"]["harnesses"] = serde_json::json!(["codex"]);
    assert!(serde_json::from_value::<TargetDiscoveryDocument>(wire).is_err());
}

#[test]
fn node_runtime_lanes_marker_alone_makes_extensions_non_empty() {
    assert!(TargetDiscoveryExtensions::default().is_empty());
    let extensions = TargetDiscoveryExtensions {
        node_runtime_lanes: Some(TargetNodeRuntimeLanesDiscovery {
            kind: NODE_RUNTIME_LANES_KIND.to_owned(),
        }),
        ..TargetDiscoveryExtensions::default()
    };
    assert!(!extensions.is_empty());
}

#[test]
fn run_history_discovery_uses_the_versioned_camel_case_wire_shape() {
    let document = TargetDiscoveryDocument::direct(TargetAuthentication::None).with_run_history(
        TargetRunHistoryDiscovery {
            kind: RUN_HISTORY_TIMELINE_KIND.to_owned(),
            base_url: "http://127.0.0.1:8080".to_owned(),
            route_templates: TargetRunHistoryRoutes {
                list: "/native-v2/run-history{?after}".to_owned(),
                detail: "/native-v2/run-history/{run_id}".to_owned(),
                page: "/native-v2/run-history/{run_id}/page{?after}".to_owned(),
            },
        },
    );
    let value = serde_json::to_value(document).assert_value();
    assert!(value["extensions"].get("run_history").is_none());
    assert_eq!(
        value["extensions"]["run_history_timeline"],
        serde_json::json!({
            "kind": "zeroshot.run-history-timeline/v2",
            "baseUrl": "http://127.0.0.1:8080",
            "routeTemplates": {
                "list": "/native-v2/run-history{?after}",
                "detail": "/native-v2/run-history/{run_id}",
                "page": "/native-v2/run-history/{run_id}/page{?after}"
            }
        })
    );
}

#[test]
fn uuid_v7_validation_is_canonical_and_versioned() {
    assert!(is_canonical_uuid_v7(&RunId::new(
        "018f5e78-7f95-7c22-8d98-3f15af20c991"
    )));
    for invalid in [
        "018f5e78-7f95-4c22-8d98-3f15af20c991",
        "018F5E78-7F95-7C22-8D98-3F15AF20C991",
        "run-018f5e78-7f95-7c22-8d98-3f15af20c991",
    ] {
        assert!(!is_canonical_uuid_v7(&RunId::new(invalid)));
    }
}

#[test]
fn target_request_debug_redacts_ephemeral_values() {
    let request = serde_json::from_str::<TargetRunRequest>(include_str!(
        "../../tests/fixtures/native-v2-target-request.json"
    ));
    assert!(request.is_ok());
    let Ok(request) = request else {
        return;
    };
    let debug = format!("{request:?}");
    assert!(!debug.contains("environment-secret"));
    assert!(!debug.contains("github-secret"));
    assert!(!debug.contains("resolver-secret"));
    assert!(debug.contains("OPENAI_API_KEY"));
}

const BOT_NAME: &str = "zeroshot-app[bot]";
const BOT_EMAIL: &str = "326899010+zeroshot-app[bot]@users.noreply.github.com";
const CO_AUTHOR_NAME: &str = "Ada Lovelace";
const CO_AUTHOR_EMAIL: &str = "ada@example.com";
/// Run and resume requests validate both host-selected identities alike.
const IDENTITY_FIELDS: [&str; 2] = ["commitIdentity", "commitCoAuthor"];

fn fixture_request() -> TargetRunRequest {
    serde_json::from_str(include_str!(
        "../../tests/fixtures/native-v2-target-request.json"
    ))
    .assert_value()
}

#[test]
fn absent_commit_identity_and_co_author_keep_older_requests_and_their_bytes_unchanged() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/native-v2-target-request.json"
    ))
    .assert_value();
    let older = fixture_request();
    assert_eq!(
        (&older.commit_identity, &older.commit_co_author),
        (&None, &None)
    );
    let encoded = serde_json::to_string(&older).assert_value();
    assert!(!encoded.contains("commitIdentity") && !encoded.contains("commitCoAuthor"));
    assert!(encoded.ends_with(r#""githubToken":"github-secret"}"#));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&encoded).assert_value(),
        fixture
    );

    let mut identified = older.clone();
    identified.commit_identity = Some(CommitIdentity::new(BOT_NAME, BOT_EMAIL).assert_value());
    identified.commit_co_author =
        Some(CommitIdentity::new(CO_AUTHOR_NAME, CO_AUTHOR_EMAIL).assert_value());
    let mut decoded: TargetRunRequest =
        serde_json::from_str(&serde_json::to_string(&identified).assert_value()).assert_value();
    assert_eq!(decoded, identified);
    decoded.commit_identity = None;
    decoded.commit_co_author = None;
    assert_eq!(serde_json::to_string(&decoded).assert_value(), encoded);
}

#[test]
fn commit_identity_and_co_author_round_trip_as_exact_names_and_emails() {
    let mut request = serde_json::to_value(fixture_request()).assert_value();
    request["commitIdentity"] = serde_json::json!({"name": BOT_NAME, "email": BOT_EMAIL});
    request["commitCoAuthor"] =
        serde_json::json!({"name": CO_AUTHOR_NAME, "email": CO_AUTHOR_EMAIL});
    let decoded = serde_json::from_value::<TargetRunRequest>(request.clone()).assert_value();
    let identity = decoded.commit_identity.as_ref().assert_value();
    assert_eq!((identity.name(), identity.email()), (BOT_NAME, BOT_EMAIL));
    let co_author = decoded.commit_co_author.as_ref().assert_value();
    assert_eq!(
        (co_author.name(), co_author.email()),
        (CO_AUTHOR_NAME, CO_AUTHOR_EMAIL)
    );
    assert_eq!(serde_json::to_value(&decoded).assert_value(), request);
    let debug = format!("{decoded:?}");
    assert!(debug.contains(BOT_EMAIL) && debug.contains(CO_AUTHOR_EMAIL));
    let boundary = "n".repeat(256);
    assert_eq!(
        CommitIdentity::new(boundary.as_str(), BOT_EMAIL)
            .assert_value()
            .name(),
        boundary
    );
}

fn commit_identity_schema() -> jsonschema::Validator {
    let schema = serde_json::to_value(schemars::schema_for!(CommitIdentity)).assert_value();
    jsonschema::validator_for(&schema).assert_value()
}

#[test]
fn commit_identity_rejects_values_that_are_not_one_exact_git_identity() {
    let schema = commit_identity_schema();
    let assert_requests_rejected = |identity: &serde_json::Value| {
        for field in IDENTITY_FIELDS {
            let mut request = serde_json::to_value(fixture_request()).assert_value();
            request[field] = identity.clone();
            assert!(
                serde_json::from_value::<TargetRunRequest>(request).is_err(),
                "run {field} {identity}"
            );
            let mut resume =
                serde_json::json!({"runId": "run-1", "partId":"run-1", "successorPartId": "run-2"});
            resume[field] = identity.clone();
            assert!(
                serde_json::from_value::<crate::RunResumeParams>(resume).is_err(),
                "resume {field} {identity}"
            );
        }
    };
    let oversized = "e".repeat(257);
    let invalid = [
        "",
        "  ",
        ",;",
        " .\"'\\: ",
        "\u{7}bell",
        "line\nbreak",
        "carriage\rreturn",
        "tab\tseparated",
        "\u{7f}delete",
        "\u{85}next",
        "open<",
        "close>",
        &oversized,
    ];
    for value in invalid {
        assert!(
            CommitIdentity::new(value, BOT_EMAIL).is_err(),
            "name {value:?}"
        );
        assert!(
            CommitIdentity::new(BOT_NAME, value).is_err(),
            "email {value:?}"
        );
        for identity in [
            serde_json::json!({"name": value, "email": BOT_EMAIL}),
            serde_json::json!({"name": BOT_NAME, "email": value}),
        ] {
            assert!(!schema.is_valid(&identity), "schema {identity}");
            assert_requests_rejected(&identity);
        }
    }
    for identity in [
        serde_json::json!({"name": BOT_NAME}),
        serde_json::json!({"email": BOT_EMAIL}),
        serde_json::json!({"name": BOT_NAME, "email": BOT_EMAIL, "login": "zeroshot-app"}),
        serde_json::json!(format!("{BOT_NAME} <{BOT_EMAIL}>")),
    ] {
        assert!(!schema.is_valid(&identity), "schema {identity}");
        assert_requests_rejected(&identity);
    }
    let boundary = "n".repeat(256);
    for name in [BOT_NAME, "Jr.", "Zoë", "'quoted name'", boundary.as_str()] {
        let identity = serde_json::json!({"name": name, "email": BOT_EMAIL});
        assert!(schema.is_valid(&identity), "schema {identity}");
        assert!(serde_json::from_value::<CommitIdentity>(identity).is_ok());
    }
}

#[test]
fn resume_params_carry_an_optional_commit_identity_and_co_author() {
    let older = serde_json::json!({"runId": "run-1"});
    let resume = serde_json::from_value::<crate::RunResumeParams>(older.clone()).assert_value();
    assert_eq!(
        (&resume.commit_identity, &resume.commit_co_author),
        (&None, &None)
    );
    assert_eq!(serde_json::to_value(&resume).assert_value(), older);

    let mut identified = older;
    identified["commitIdentity"] = serde_json::json!({"name": BOT_NAME, "email": BOT_EMAIL});
    identified["commitCoAuthor"] =
        serde_json::json!({"name": CO_AUTHOR_NAME, "email": CO_AUTHOR_EMAIL});
    let resume =
        serde_json::from_value::<crate::RunResumeParams>(identified.clone()).assert_value();
    assert_eq!(
        resume.commit_identity,
        Some(CommitIdentity::new(BOT_NAME, BOT_EMAIL).assert_value())
    );
    assert_eq!(
        resume.commit_co_author,
        Some(CommitIdentity::new(CO_AUTHOR_NAME, CO_AUTHOR_EMAIL).assert_value())
    );
    assert_eq!(serde_json::to_value(&resume).assert_value(), identified);
    assert!(format!("{resume:?}").contains(CO_AUTHOR_EMAIL));
    for field in IDENTITY_FIELDS {
        let mut invalid = identified.clone();
        invalid[field]["name"] = serde_json::json!("line\nbreak");
        assert!(
            serde_json::from_value::<crate::RunResumeParams>(invalid).is_err(),
            "{field}"
        );
    }
}

#[test]
fn static_connection_debug_redacts_values_and_validates_shape() {
    let values = StaticConnectionValues::new(BTreeMap::from([(
        EnvironmentVariableName::new("TOKEN").assert_value(),
        "secret-value".to_owned(),
    )]))
    .assert_value();
    let debug = format!("{values:?}");
    assert!(debug.contains("TOKEN"));
    assert!(!debug.contains("secret-value"));
    assert!(StaticConnectionValues::new(BTreeMap::new()).is_err());
}

#[test]
fn enabled_runtime_harnesses_have_their_own_versioned_catalog() {
    let lane = crate::RuntimeLane::new("opencode", "openai").assert_value();
    for authentication in [
        TargetAuthentication::None,
        TargetAuthentication::PrivateCapability,
        TargetAuthentication::HostedOauth,
    ] {
        let document = TargetDiscoveryDocument::direct(authentication)
            .with_node_runtime_lanes()
            .with_decision_models()
            .with_runtime_harnesses(
                TargetRuntimeHarnessesDiscovery::new(vec![lane.clone()]).assert_value(),
            );
        assert!(!document.extensions.is_empty());
        let wire = serde_json::to_value(&document).assert_value();
        assert_eq!(
            wire["extensions"]["node_runtime_lanes"],
            serde_json::json!({"kind":NODE_RUNTIME_LANES_KIND})
        );
        assert_eq!(
            wire["extensions"]["decision_models"],
            serde_json::json!({"kind":DECISION_MODELS_KIND})
        );
        assert_eq!(
            wire["extensions"]["runtime_harnesses"],
            serde_json::json!({
                "kind":RUNTIME_HARNESSES_KIND, "lanes":[{"harness":"opencode","provider":"openai"}]
            })
        );
        assert_eq!(
            serde_json::from_value::<TargetDiscoveryDocument>(wire).assert_value(),
            document
        );
    }
    let extension_only = TargetDiscoveryExtensions {
        runtime_harnesses: Some(TargetRuntimeHarnessesDiscovery::new(vec![lane]).assert_value()),
        ..Default::default()
    };
    assert!(!extension_only.is_empty());
}

#[test]
fn runtime_harness_catalog_rejects_duplicate_unbounded_or_malformed_entries() {
    let lane = crate::RuntimeLane::new("opencode", "openai").assert_value();
    assert!(TargetRuntimeHarnessesDiscovery::new(vec![lane.clone(), lane.clone()]).is_err());
    let too_many = (0..=MAX_TARGET_RUNTIME_LANES)
        .map(|index| crate::RuntimeLane::new(format!("harness-{index}"), "provider").assert_value())
        .collect();
    assert!(TargetRuntimeHarnessesDiscovery::new(too_many).is_err());
    for lanes in [
        serde_json::json!([lane.clone(), lane]),
        serde_json::json!([{"harness":"", "provider":"provider"}]),
        serde_json::json!([{"harness":"opencode","provider":"openai","extra":true}]),
    ] {
        assert!(
            serde_json::from_value::<TargetRuntimeHarnessesDiscovery>(
                serde_json::json!({"kind":RUNTIME_HARNESSES_KIND,"lanes":lanes})
            )
            .is_err()
        );
    }
    let mut direct = TargetRuntimeHarnessesDiscovery::new(Vec::new()).assert_value();
    direct.lanes = vec![crate::RuntimeLane::new("same", "same").assert_value(); 2];
    assert!(direct.validate().is_err());
}

#[test]
fn script_capability_has_its_own_strict_marker() {
    let document =
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_script_bindings();
    let mut wire = serde_json::to_value(document).unwrap();
    assert_eq!(
        wire["extensions"]["script_bindings"],
        serde_json::json!({"kind": SCRIPT_BINDINGS_KIND})
    );
    wire["extensions"]["script_bindings"]["effects"] = serde_json::json!(true);
    assert!(serde_json::from_value::<TargetDiscoveryDocument>(wire).is_err());
}

#[test]
fn decision_capability_has_its_own_strict_marker_and_preserves_unknown_extensions() {
    let value = serde_json::to_value(
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_decision_models(),
    )
    .unwrap();
    assert_eq!(
        value["extensions"]["decision_models"],
        serde_json::json!({"kind":DECISION_MODELS_KIND})
    );
    let mut changed = value.clone();
    changed["extensions"]["future_extension"] = serde_json::json!({"unrecognized":true});
    assert!(serde_json::from_value::<TargetDiscoveryDocument>(changed).is_ok());
    let mut changed = value;
    changed["extensions"]["decision_models"]["unexpected"] = serde_json::json!(true);
    assert!(serde_json::from_value::<TargetDiscoveryDocument>(changed).is_err());
    assert!(
        !TargetDiscoveryDocument::direct(TargetAuthentication::None)
            .with_decision_models()
            .extensions
            .is_empty()
    );
}

#[test]
fn issue_reference_capability_has_its_own_strict_marker() {
    let document =
        TargetDiscoveryDocument::direct(TargetAuthentication::None).with_issue_references();
    assert!(!document.extensions.is_empty());
    let value = serde_json::to_value(document).unwrap();
    assert_eq!(
        value["extensions"]["issue_references"],
        serde_json::json!({"kind":ISSUE_REFERENCES_KIND})
    );
    let mut changed = value;
    changed["extensions"]["issue_references"]["unexpected"] = serde_json::json!(true);
    assert!(serde_json::from_value::<TargetDiscoveryDocument>(changed).is_err());
}

fn size_descriptor(id: &str, description: &str) -> RunSizeDescriptor {
    RunSizeDescriptor::new(crate::RunSize::new(id).assert_value(), description).assert_value()
}

#[test]
fn size_descriptions_keep_their_explicit_utf8_byte_limit() {
    let id = crate::RunSize::new("custom").assert_value();
    for (description, valid) in [("é".repeat(512), true), ("é".repeat(513), false)] {
        assert_eq!(
            RunSizeDescriptor::new(id.clone(), &description).is_ok(),
            valid
        );
        assert_eq!(
            serde_json::from_value::<RunSizeDescriptor>(serde_json::json!({
                "id":id, "description":description,
            }))
            .is_ok(),
            valid
        );
    }
}

#[test]
fn run_size_discovery_preserves_target_descriptions_and_default() {
    let catalog = TargetRunSizesDiscovery::new(
        Some(crate::RunSize::new("custom-big-box").assert_value()),
        vec![
            size_descriptor("custom-big-box", "48 vCPU, 192 GiB RAM"),
            size_descriptor("gpu", "One target-owned accelerator"),
        ],
    )
    .assert_value();
    let document =
        TargetDiscoveryDocument::direct(TargetAuthentication::HostedOauth).with_run_sizes(catalog);
    let wire = serde_json::to_value(&document).assert_value();
    assert_eq!(
        wire["extensions"]["run_size_catalog"],
        serde_json::json!({
            "kind": RUN_SIZES_KIND,
            "default": "custom-big-box",
            "sizes": [
                {"id":"custom-big-box", "description":"48 vCPU, 192 GiB RAM"},
                {"id":"gpu", "description":"One target-owned accelerator"}
            ]
        })
    );
    assert!(!document.extensions.is_empty());
    assert_eq!(
        serde_json::from_value::<TargetDiscoveryDocument>(wire).assert_value(),
        document
    );
}

#[test]
fn run_size_catalog_requires_unique_ids_and_an_offered_default() {
    let descriptor = size_descriptor("xxl", "16 vCPU, 64 GiB RAM");
    assert!(TargetRunSizesDiscovery::new(None, Vec::new()).is_ok());
    assert!(TargetRunSizesDiscovery::new(None, vec![descriptor.clone()]).is_err());
    assert!(
        TargetRunSizesDiscovery::new(
            Some(crate::RunSize::new("unknown").assert_value()),
            vec![descriptor.clone()]
        )
        .is_err()
    );
    assert!(TargetRunSizesDiscovery::new(Some(descriptor.id.clone()), Vec::new()).is_err());
    assert!(
        TargetRunSizesDiscovery::new(
            Some(descriptor.id.clone()),
            vec![descriptor.clone(), descriptor.clone()]
        )
        .is_err()
    );
    let mut catalog =
        TargetRunSizesDiscovery::new(Some(descriptor.id.clone()), vec![descriptor.clone()])
            .assert_value();
    catalog.kind = "openengine.run-sizes/v1".to_owned();
    assert!(catalog.validate().is_err());
    catalog.kind = RUN_SIZES_KIND.to_owned();
    catalog.sizes.push(descriptor);
    assert!(catalog.validate().is_err());
    let too_many = (0..=MAX_TARGET_RUN_SIZES)
        .map(|index| size_descriptor(&format!("size-{index}"), "Target-owned machine"))
        .collect();
    assert!(
        TargetRunSizesDiscovery::new(Some(crate::RunSize::new("size-0").assert_value()), too_many)
            .is_err()
    );
}

#[test]
fn discovery_ignores_legacy_and_future_size_extensions_without_name_fallbacks() {
    let wire = serde_json::to_value(TargetDiscoveryDocument::direct(TargetAuthentication::None))
        .assert_value();
    for (key, extension) in [
        (
            "run_sizes",
            serde_json::json!({"kind":"openengine.run-sizes/v1", "sizes":["medium","large","xl"]}),
        ),
        (
            "run_size_catalog",
            serde_json::json!({"kind":"openengine.run-sizes/v999", "futureShape":true}),
        ),
    ] {
        let mut value = wire.clone();
        value["extensions"][key] = extension;
        let decoded: TargetDiscoveryDocument = serde_json::from_value(value).assert_value();
        assert!(decoded.extensions.run_size_catalog.is_none());
    }
    let mut invalid = wire;
    invalid["extensions"]["run_size_catalog"] = serde_json::json!({
        "kind":RUN_SIZES_KIND, "default":"custom", "sizes":["custom"]
    });
    assert!(serde_json::from_value::<TargetDiscoveryDocument>(invalid).is_err());
}

#[test]
fn run_size_catalog_rejects_invalid_descriptions_and_cross_field_wire_values() {
    for description in [
        "".to_owned(),
        " ".to_owned(),
        "a\nb".to_owned(),
        "é".repeat(513),
    ] {
        assert!(
            RunSizeDescriptor::new(
                crate::RunSize::new("custom").assert_value(),
                description.clone()
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<RunSizeDescriptor>(serde_json::json!({
                "id":"custom", "description":description
            }))
            .is_err()
        );
    }
    assert!(
        RunSizeDescriptor::new(
            crate::RunSize::new("custom").assert_value(),
            "é".repeat(512)
        )
        .is_ok()
    );
    let valid = serde_json::json!({
        "kind":RUN_SIZES_KIND,
        "default":"custom",
        "sizes":[{"id":"custom", "description":"Target-owned resources"}]
    });
    for pointer in ["/default", "/sizes/0/description"] {
        let mut invalid = valid.clone();
        *invalid.pointer_mut(pointer).assert_value() = serde_json::json!("missing");
        if pointer.ends_with("description") {
            *invalid.pointer_mut(pointer).assert_value() =
                serde_json::json!("bad\u{1b}description");
        }
        assert!(serde_json::from_value::<TargetRunSizesDiscovery>(invalid).is_err());
    }
    let mut duplicate = valid.clone();
    duplicate["sizes"]
        .as_array_mut()
        .assert_value()
        .push(serde_json::json!({"id":"custom", "description":"Different description"}));
    assert!(serde_json::from_value::<TargetRunSizesDiscovery>(duplicate).is_err());
    let mut invalid = valid.clone();
    invalid["sizes"][0]["extra"] = serde_json::json!(true);
    assert!(serde_json::from_value::<TargetRunSizesDiscovery>(invalid).is_err());
    let mut invalid = valid;
    invalid["extra"] = serde_json::json!(true);
    assert!(serde_json::from_value::<TargetRunSizesDiscovery>(invalid).is_err());
    let descriptor = RunSizeDescriptor {
        id: crate::RunSize::new("custom").assert_value(),
        description: "bad\u{1b}description".to_owned(),
    };
    assert!(TargetRunSizesDiscovery::new(Some(descriptor.id.clone()), vec![descriptor]).is_err());
}

#[test]
fn workspace_export_is_an_optional_strict_http_contract() {
    let params = super::RunExportWorkspaceParams {
        run_id: crate::RunId::new("run-export"),
        from_checkpoint: None,
    };
    assert_eq!(
        serde_json::to_value(&params).unwrap(),
        serde_json::json!({"runId":"run-export"})
    );
    let selected = serde_json::json!({"runId":"run-export", "fromCheckpoint":"entry-1"});
    let params: super::RunExportWorkspaceParams = serde_json::from_value(selected.clone()).unwrap();
    assert_eq!(serde_json::to_value(params).unwrap(), selected);
    for invalid in [
        serde_json::json!({"fromCheckpoint":"entry-1"}),
        serde_json::json!({"runId":"run-export", "path":"/storage"}),
        serde_json::json!({"runId":"run-export", "fromCheckpoint":""}),
    ] {
        assert!(serde_json::from_value::<super::RunExportWorkspaceParams>(invalid).is_err());
    }
    let value = serde_json::json!({"workspace_export": {"kind": super::WORKSPACE_EXPORT_KIND, "route_template":"/native-v2/runs/{run_id}/export-workspace"}});
    let extensions: super::TargetDiscoveryExtensions =
        serde_json::from_value(value.clone()).unwrap();
    assert!(!extensions.is_empty());
    assert_eq!(serde_json::to_value(extensions).unwrap(), value);
    assert!(serde_json::from_value::<super::TargetDiscoveryExtensions>(serde_json::json!({"workspace_export": {"kind":super::WORKSPACE_EXPORT_KIND,"route_template":"/runs/{run_id}/export", "extra":true}})).is_err());
    assert!(serde_json::from_value::<super::TargetHostedRunRoutes>(serde_json::json!({"list":"/runs", "status":"/runs/{run_id}", "watch":"/watch", "logs":"/logs", "force":"/force", "export_workspace":"/export"})).is_err());
}

#[test]
fn suspension_wait_and_vector_markers_have_strict_independent_shapes() {
    let base = TargetDiscoveryDocument::direct(TargetAuthentication::None).with_run_suspension();
    let value = serde_json::to_value(&base).assert_value();
    for (key, kind) in [
        ("request_wait", "openengine.request-wait/v1"),
        ("run_suspension", "openengine.run-suspension/v1"),
        ("run_vectors", "openengine.run-vectors/v1"),
    ] {
        assert_eq!(value["extensions"][key], serde_json::json!({"kind":kind}));
        let mut invalid = value.clone();
        invalid["extensions"][key]["extra"] = serde_json::json!(true);
        assert!(serde_json::from_value::<TargetDiscoveryDocument>(invalid).is_err());
    }
    let mut unknown = value;
    unknown["extensions"]["future_capability"] = serde_json::json!({"anything":true});
    serde_json::from_value::<TargetDiscoveryDocument>(unknown).assert_value();
}

#[test]
fn hosted_run_controls_leave_the_strict_v1_routes_unchanged() {
    let routes = serde_json::json!({
        "list":"/runs", "status":"/runs/{run_id}", "watch":"/runs/{run_id}/watch",
        "logs":"/runs/{run_id}/logs", "force":"/runs/{run_id}/force"
    });
    let controls = serde_json::json!({
        "kind":super::HOSTED_RUN_CONTROLS_KIND,
        "route_templates":{
            "suspend":"/runs/{run_id}/suspend", "vectors":"/runs/{run_id}/vectors",
            "vector":"/runs/{run_id}/vector"
        }
    });
    let value = serde_json::json!({
        "hosted_runs":{
            "kind":"zeroshot.hosted-runs/v6", "base_url":"https://target.example",
            "route_templates":routes
        },
        "hosted_run_controls":controls
    });
    let extensions: super::TargetDiscoveryExtensions =
        serde_json::from_value(value.clone()).assert_value();
    assert_eq!(serde_json::to_value(extensions).assert_value(), value);
    #[derive(serde::Deserialize)]
    struct LegacyExtensions {
        hosted_runs: super::TargetHostedRunsDiscovery,
    }
    let legacy: LegacyExtensions = serde_json::from_value(value).assert_value();
    assert_eq!(
        serde_json::to_value(legacy.hosted_runs.route_templates).assert_value(),
        routes
    );
    for name in ["suspend", "vectors", "vector"] {
        let mut invalid = routes.clone();
        invalid[name] = serde_json::json!("/runs/{run_id}/new");
        assert!(serde_json::from_value::<super::TargetHostedRunRoutes>(invalid).is_err());
    }
    let extensions: super::TargetDiscoveryExtensions =
        serde_json::from_value(serde_json::json!({"hosted_run_controls":controls})).assert_value();
    assert!(!extensions.is_empty());
    for pointer in ["/extra", "/route_templates/extra"] {
        let mut invalid = controls.clone();
        if pointer == "/extra" {
            invalid["extra"] = serde_json::json!(true);
        } else {
            invalid["route_templates"]["extra"] = serde_json::json!(true);
        }
        assert!(
            serde_json::from_value::<super::TargetHostedRunControlsDiscovery>(invalid).is_err()
        );
    }
}

#[test]
fn request_marker_is_an_independent_exact_discovery_capability() {
    for auth in [
        TargetAuthentication::None,
        TargetAuthentication::PrivateCapability,
        TargetAuthentication::HostedOauth,
    ] {
        let base = TargetDiscoveryDocument::direct(auth).with_run_suspension();
        assert!(base.extensions.request_ask.is_none());
        let serial = base.with_request_ask();
        assert!(serial.extensions.request_ids.is_none());
        let enabled = serial.with_request_ids();
        let mut value = serde_json::to_value(&enabled).assert_value();
        assert_eq!(
            value["extensions"]["request_ask"],
            serde_json::json!({"kind":"openengine.request-ask/v1"})
        );
        assert_eq!(
            serde_json::from_value::<TargetDiscoveryDocument>(value.clone()).assert_value(),
            enabled
        );
        value["extensions"]["request_ask"]["bounds"] = serde_json::json!({});
        assert!(serde_json::from_value::<TargetDiscoveryDocument>(value).is_err());
    }
}

#[test]
fn execution_capabilities_round_trip_only_public_credential_metadata() {
    use crate::{ConnectionKey, EnvironmentVariableName, RuntimeLane};
    use std::collections::BTreeSet;

    let legacy = TargetExecutionCapabilities::default();
    let lane = RuntimeLane::new("codex", "openai").assert_value();
    let key = ConnectionKey::new("code").assert_value();
    let api = EnvironmentVariableName::new("OPENAI_API_KEY").assert_value();
    let extra = EnvironmentVariableName::new("OPENAI_ORG_ID").assert_value();
    let fields = BTreeSet::from([api.clone()]);
    assert!(!legacy.supports_login(&lane));
    assert!(!legacy.supplies(&key, &fields));
    let mut caps = TargetExecutionCapabilities {
        native_login: true,
        native_providers: vec!["codex/openai".into()],
        connections: vec!["code".into()],
        slots: Some(2),
        ..legacy
    };
    assert!(!caps.supplies(&key, &fields));
    caps.connection_fields
        .insert("code".into(), vec![api.clone()]);
    assert!(caps.supports_login(&lane));
    assert!(caps.supplies(&key, &fields));
    assert!(!caps.supplies(&key, &BTreeSet::from([api, extra])));
    let mut document = TargetDiscoveryDocument::direct(TargetAuthentication::None);
    document.extensions.execution_capabilities = Some(caps.clone());
    let json = serde_json::to_value(&document).assert_value();
    let inventory = &json["extensions"]["execution_capabilities"];
    assert_eq!(inventory["kind"], TARGET_EXECUTION_CAPABILITIES_KIND);
    assert_eq!(
        inventory["connectionFields"]["code"],
        serde_json::json!(["OPENAI_API_KEY"])
    );
    let decoded: TargetDiscoveryDocument = serde_json::from_value(json).assert_value();
    assert_eq!(decoded.extensions.execution_capabilities, Some(caps));
}

#[test]
fn execution_capabilities_reject_malformed_inventory_instead_of_downgrading() {
    use serde_json::json;
    let legacy = json!({"future": 33});
    assert!(
        serde_json::from_value::<TargetDiscoveryExtensions>(legacy)
            .assert_value()
            .is_empty()
    );
    assert!(
        serde_json::from_value::<TargetDiscoveryExtensions>(json!({"execution_capabilities":null}))
            .is_err()
    );
    for (name, value) in [
        ("kind", json!("openengine.execution-capabilities/v99")),
        ("slots", json!(0)),
        ("slots", json!(32768)),
        ("cpu", json!(0)),
        ("memoryMiB", json!(0)),
        ("labels", json!({"invalid key":"data"})),
        ("connections", json!(["a", ""])),
        ("connectionFields", json!({"missing":["TOKEN"]})),
        ("nativeProviders", json!(["malformed\nname"])),
        ("secrets", json!({})),
    ] {
        let mut payload =
            serde_json::to_value(TargetExecutionCapabilities::default()).assert_value();
        payload[name] = value;
        let doc = json!({"execution_capabilities":payload});
        assert!(
            serde_json::from_value::<TargetDiscoveryExtensions>(doc).is_err(),
            "{name}"
        );
    }
}
