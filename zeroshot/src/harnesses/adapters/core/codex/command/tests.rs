use super::app_server_args;

#[test]
fn explicit_sandbox_overrides_authored_toml_in_both_argument_orders() {
    for sandbox in [
        vec!["--sandbox", "read-only"],
        vec!["--sandbox=read-only"],
        vec!["-s", "read-only"],
        vec!["-sread-only"],
        vec!["-s=read-only"],
    ] {
        let config = ["--config", "sandbox_mode=\"danger-full-access\""];
        for args in [
            sandbox
                .iter()
                .chain(config.iter())
                .copied()
                .collect::<Vec<_>>(),
            config.iter().chain(sandbox.iter()).copied().collect(),
        ] {
            let translated = app_server_args(args.iter().map(|arg| (*arg).to_owned()).collect());
            assert_eq!(
                translated.last().map(String::as_str),
                Some("sandbox_mode=\"read-only\""),
                "{args:?}: {translated:?}"
            );
        }
    }
}

#[test]
fn native_bypass_overrides_sandbox_and_authored_toml_in_both_argument_orders() {
    for bypass in ["--dangerously-bypass-approvals-and-sandbox", "--yolo"] {
        let restrictions = [
            "--sandbox",
            "read-only",
            "-c",
            "sandbox_mode=\"read-only\"",
            "--config",
            "approval_policy=\"on-request\"",
        ];
        for args in [
            std::iter::once(bypass)
                .chain(restrictions)
                .collect::<Vec<_>>(),
            restrictions.into_iter().chain([bypass]).collect(),
        ] {
            let translated = app_server_args(args.iter().map(|arg| (*arg).to_owned()).collect());
            assert_eq!(
                translated.last().map(String::as_str),
                Some("sandbox_mode=\"danger-full-access\""),
                "{args:?}: {translated:?}"
            );
            assert_eq!(
                translated
                    .iter()
                    .rev()
                    .find(|arg| arg.starts_with("approval_policy="))
                    .map(String::as_str),
                Some("approval_policy=\"never\""),
                "{args:?}: {translated:?}"
            );
        }
    }
}

#[test]
fn node_startup_leaves_effort_to_the_turn_protocol() {
    let mut argv = Vec::new();
    super::add_node_args(&mut argv, "opaque/model");
    assert_eq!(argv, ["--config", "model=\"opaque/model\""]);
}
