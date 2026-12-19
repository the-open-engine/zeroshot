use openengine_cluster_protocol::*;
use serde_json::json;

fn capability() -> TargetWorldDiscovery {
    TargetWorldDiscovery {
        kind: WORLD_READ_KIND.into(),
        view: "/world/v1/view".into(),
        changes: Some("/world/v1/changes".into()),
        repository: Some("/world/v1/repository".into()),
        execution_history: Some("/world/v1/execution-history".into()),
    }
}

#[test]
fn world_discovery_is_opt_in_versioned_and_independent_of_hosted_routes() {
    let mut document = TargetDiscoveryDocument::direct(TargetAuthentication::PrivateCapability);
    assert!(document.extensions.world.is_none());
    assert!(
        serde_json::to_value(&document)
            .unwrap()
            .get("extensions")
            .is_none()
    );
    let extension = capability();
    extension.validate().unwrap();
    document.extensions.world = Some(extension.clone());
    assert!(!document.extensions.is_empty());
    let roundtrip: TargetDiscoveryDocument =
        serde_json::from_value(serde_json::to_value(document).unwrap()).unwrap();
    assert_eq!(roundtrip.extensions.world, Some(extension));
    let future: TargetDiscoveryExtensions =
        serde_json::from_value(json!({"world": {"kind":"world.read/v2", "different":true}}))
            .unwrap();
    assert!(future.world.is_none());
    assert!(
        serde_json::from_value::<TargetDiscoveryExtensions>(
            json!({"world":{"kind":WORLD_READ_KIND}})
        )
        .is_err()
    );
    let mut unknown = serde_json::to_value(capability()).unwrap();
    unknown["write"] = json!("/write");
    assert!(serde_json::from_value::<TargetDiscoveryExtensions>(json!({"world":unknown})).is_err());
}

#[test]
fn world_routes_reject_external_and_ambiguous_destinations() {
    for route in [
        "https://example.invalid/view",
        "//example.invalid/view",
        "/\\example.invalid",
        "/../view",
        "/./view",
        "/%2f%2fexample.invalid",
        "/view?token=secret",
        "/view#fragment",
        "relative",
        "/{repository_id}",
        "/\nview",
    ] {
        for field in ["view", "changes", "repository", "executionHistory"] {
            let mut value = serde_json::to_value(capability()).unwrap();
            value[field] = json!(route);
            assert!(
                serde_json::from_value::<TargetDiscoveryExtensions>(json!({"world":value}))
                    .is_err(),
                "{field}: {route}"
            );
        }
    }
    let minimal: TargetDiscoveryExtensions =
        serde_json::from_value(json!({"world":{"kind":WORLD_READ_KIND,"view":"/view"}})).unwrap();
    assert!(minimal.world.unwrap().changes.is_none());
}
