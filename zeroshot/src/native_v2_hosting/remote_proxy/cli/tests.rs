use super::*;
use openengine_cluster_testkit::assertions::AssertValue;

fn login() -> UpstreamCli {
    UpstreamCli {
        origin: "https://control.example".to_owned(),
        organization: uuid::Uuid::now_v7().to_string(),
        placeholder: format!("zs_credential_{}", "a".repeat(43)),
    }
}

#[test]
fn requires_canonical_granted_origin_and_placeholder() {
    let mut scope = UpstreamProxy {
        cli: Some(login()),
        hosts: vec!["control.example".into()],
        grant: "private".into(),
        mcp: None,
    };
    assert!(validated(&scope).is_ok());
    for origin in [
        "http://control.example",
        "https://control.example:8443",
        "https://redirect.example",
        "https://user@control.example",
        "https://control.example/",
        "https://control.example#other",
    ] {
        scope.cli = Some(UpstreamCli {
            origin: origin.into(),
            ..login()
        });
        assert!(validated(&scope).is_err());
    }
    scope.cli = Some(UpstreamCli {
        placeholder: "zrc_secret".into(),
        ..login()
    });
    assert!(validated(&scope).is_err());
}

#[test]
fn only_explicit_platform_commands_use_the_attempt_login() {
    let login = login();
    for (target, expected) in [("platform", true), ("another", false)] {
        let mut command = Command::new("zeroshot");
        let home = tempfile::tempdir().assert_value();
        let descriptor = Bootstrap {
            login: login.clone(),
            proxy: "http://run:password@127.0.0.1:4321".into(),
            ca: "private.pem".into(),
        };
        let args = [
            "status",
            "01910000-0000-7000-8000-000000000001",
            "--target",
            target,
        ]
        .map(OsString::from);
        configure(&mut command, home.path(), descriptor, &args).assert_value();
        let values: std::collections::BTreeMap<_, _> = command
            .get_envs()
            .filter_map(|(key, value)| Some((key.to_str()?, value?.to_str()?)))
            .collect();
        assert_eq!(
            values.get("ZEROSHOT_API_KEY").copied(),
            expected.then_some(login.placeholder.as_str())
        );
        assert_eq!(
            values.get("ZEROSHOT_ORGANIZATION").copied(),
            expected.then_some(login.organization.as_str())
        );
        assert_eq!(
            values.get("SSL_CERT_FILE").copied(),
            expected.then_some("private.pem")
        );
        assert_eq!(values.get("NO_PROXY").copied(), expected.then_some(""));
        let registry = fs::read(home.path().join("targets.json")).assert_value();
        let registry: serde_json::Value = serde_json::from_slice(&registry).assert_value();
        assert_eq!(registry["targets"]["platform"]["origin"], login.origin);
        assert!(!registry.to_string().contains(&login.placeholder));
    }
}

#[test]
fn launcher_is_disposable_and_contains_no_login_on_the_command_line() {
    let directory = install(
        login(),
        "http://run:password@127.0.0.1:4321".into(),
        "ca.pem".into(),
    )
    .assert_value();
    let path = directory.path().join("zeroshot");
    let script = fs::read_to_string(&path).assert_value();
    assert!(!script.contains("password"));
    assert!(!script.contains("zs_credential_"));
    drop(directory);
    assert!(!path.exists());
}
