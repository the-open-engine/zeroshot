use super::{Fixture, success};
use openengine_cluster_protocol::{TargetAuthentication, TargetDiscoveryDocument};

#[test]
fn python_checkpoint_opt_out_uses_real_cli_discovery_and_preserves_false() {
    let fixture = Fixture::new();
    fixture.write(
        "discovery.json",
        &serde_json::to_value(
            TargetDiscoveryDocument::direct(TargetAuthentication::None).with_git_transport(),
        )
        .unwrap(),
    );
    let output = fixture
        .sdk_command(include_str!("checkpoint_opt_out.py"))
        .arg(fixture.root.path(""))
        .output()
        .unwrap();
    success(&output);
}
