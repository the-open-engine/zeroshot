use super::*;
use crate::native_v2_cli::{
    NativeV2CliCommand, NativeV2CliError, default_local_state_root, parse_native_v2_args,
};

fn parse(extra: &[&str]) -> Result<TargetServe, NativeV2CliError> {
    let command = parse_native_v2_args(
        ["target", "serve", "--connect", "https://example.org"]
            .into_iter()
            .chain(extra.iter().copied())
            .map(std::ffi::OsString::from),
    )?;
    let NativeV2CliCommand::TargetServe(serve) = command else {
        panic!("expected target serve")
    };
    Ok(serve)
}

#[test]
fn registered_onboarding_reuses_the_registration_directory_and_redacts_arguments() {
    let id = Uuid::now_v7().to_string();
    let code = "fixture-enrollment-secret";
    let command = parse(&["--registration", &id, "--enrollment-code", code]).assert_value();
    assert!(!format!("{command:?}").contains(code));
    let reverse = command.reverse.assert_value();
    assert_eq!(enrollment_code(&reverse).assert_value(), code);
    assert_eq!(
        command.storage,
        default_local_state_root()
            .assert_value()
            .join("runners")
            .join(&id)
    );
    assert_eq!(
        parse(&["--registration", &id]).assert_value().storage,
        command.storage
    );
    let other = Uuid::now_v7().to_string();
    assert_ne!(
        parse(&["--registration", &other]).assert_value().storage,
        command.storage
    );
    let rotate = parse(&[
        "--registration",
        &id,
        "--storage",
        "existing",
        "--enrollment-code",
        code,
        "--rotate",
    ])
    .assert_value();
    assert!(rotate.reverse.assert_value().rotate);
    assert_eq!(rotate.storage, Path::new("existing"));
    assert!(
        parse(&[
            "--storage",
            "legacy",
            "--enrollment-file",
            "secret",
            "--rotate"
        ])
        .is_ok()
    );
    for invalid in [
        &["--enrollment-code", code][..],
        &[
            "--registration",
            &id,
            "--enrollment-code",
            code,
            "--enrollment-file",
            "file",
        ],
        &[
            "--registration",
            &id,
            "--enrollment-code",
            code,
            "--enrollment-code",
            code,
        ],
        &["--registration", &id, "--rotate"],
        &["--registration", "not-uuid", "--enrollment-code", code],
    ] {
        let Err(error) = parse(invalid) else {
            panic!("invalid enrollment was accepted")
        };
        assert!(!format!("{error:?} {error}").contains(code));
    }
}

#[tokio::test]
async fn registered_inline_enrollment_checks_target_before_storing_or_reusing_credentials() {
    let (root, directory, listener, endpoint) = enrollment_fixture().await;
    let cli = Client::builder().no_proxy().build().assert_value();
    let expected = Uuid::now_v7();
    let mut registration = config(&endpoint);
    registration.registration = Some(expected);
    registration.enrollment_code = Some(std::ffi::OsString::from("one-use").into());
    let exchange = async |target: Uuid| {
        let (mut stream, _) = listener.accept().await.assert_value();
        let mut buffer = vec![0; 4096];
        let n = stream.read(&mut buffer).await.assert_value();
        let head = String::from_utf8_lossy(&buffer[..n]).to_ascii_lowercase();
        assert!(head.contains("authorization: bearer one-use"));
        let json =
            serde_json::json!({"targetId":target.to_string(), "token":"persistent"}).to_string();
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
            json.len()
        );
        stream.write_all(reply.as_bytes()).await.assert_value();
    };
    let (_, wrong) = tokio::join!(
        exchange(Uuid::now_v7()),
        identity(&cli, root.path(), &registration)
    );
    assert!(wrong.is_err());
    let path = directory.join("identity.json");
    assert!(!path.exists());
    let (_, first) = tokio::join!(
        exchange(expected),
        identity(&cli, root.path(), &registration)
    );
    assert_eq!(first.assert_value().credential.token, "persistent");
    assert!(
        !std::fs::read_to_string(path)
            .assert_value()
            .contains("one-use")
    );
    registration.enrollment_code = None;
    assert_eq!(
        identity(&cli, root.path(), &registration)
            .await
            .assert_value()
            .credential
            .token,
        "persistent"
    );
    registration.registration = Some(Uuid::now_v7());
    assert!(identity(&cli, root.path(), &registration).await.is_err());
}
