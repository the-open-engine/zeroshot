use super::*;
use crate::native_v2_cli::EffectCommand;
use serde_json::json;

#[tokio::test]
async fn reconcile_only_an_existing_exact_attempt_and_replay_the_verified_output() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("script-effects");
    let namespace = "fixture.publish";
    let key = "document-42";
    let status = || {
        inspect_or_confirm(
            &root,
            &EffectCommand::Status {
                namespace: namespace.into(),
                key: key.into(),
            },
        )
        .unwrap()
    };
    assert_eq!(status()["state"], "absent");
    assert!(!root.exists());
    let effect: ScriptEffect =
        serde_json::from_value(json!({"namespace":namespace,"keyField":"document"})).unwrap();
    let input = json!({"document":key,"revision":12});
    assert!(matches!(
        reserve(Some(&root), &effect, &input).await.unwrap(),
        Reservation::Granted(_)
    ));
    let pending = status();
    assert_eq!(pending["state"], "reserved");
    let receipt = temporary.path().join("receipt.json");
    std::fs::write(&receipt, br#"{"id":"remote-1"}"#).unwrap();
    let confirm = |fingerprint: &str| {
        inspect_or_confirm(
            &root,
            &EffectCommand::Confirm {
                namespace: namespace.into(),
                key: key.into(),
                fingerprint: fingerprint.into(),
                receipt: receipt.clone(),
                evidence: "read provider history".into(),
            },
        )
    };
    assert!(confirm("other").is_err());
    assert_eq!(status(), pending);
    let fingerprint = pending["fingerprint"].as_str().unwrap();
    assert_eq!(confirm(fingerprint).unwrap()["state"], "confirmed");
    assert_eq!(
        confirm(fingerprint).unwrap()["evidence"],
        "read provider history"
    );
    std::fs::write(&receipt, br#"{"id":"different"}"#).unwrap();
    assert!(confirm(fingerprint).is_err());
    let Reservation::Existing(bytes) = reserve(Some(&root), &effect, &input).await.unwrap() else {
        panic!("confirmed action issued a new grant")
    };
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"id":"remote-1"})
    );
}

#[tokio::test]
async fn invalid_keys_and_missing_host_storage_never_create_an_attempt() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("script-effects");
    let effect: ScriptEffect =
        serde_json::from_value(json!({"namespace":"fixture","keyField":"action"})).unwrap();
    for key in [Value::Null, json!("  "), json!("a".repeat(1025))] {
        assert!(matches!(
            reserve(Some(&root), &effect, &json!({"action":key})).await,
            Err(EffectError::InvalidKey)
        ));
    }
    assert!(matches!(
        reserve(None, &effect, &json!({"action":"x"})).await,
        Err(EffectError::Unavailable)
    ));
    assert!(!root.exists());
}

#[tokio::test]
async fn imported_holds_deny_every_payload_and_roll_back_the_whole_import_on_overlap() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("script-effects");
    let file = temporary.path().join("holds.json");
    let import = |keys: &[&str], evidence: &str| {
        let holds = keys
            .iter()
            .map(|key| json!({"key":key,"evidence":evidence}))
            .collect::<Vec<_>>();
        std::fs::write(
            &file,
            serde_json::to_vec(&json!({"version":1,"namespace":"fixture","holds":holds})).unwrap(),
        )
        .unwrap();
        inspect_or_confirm(
            &root,
            &EffectCommand::ImportHolds {
                namespace: "fixture".into(),
                file: file.clone(),
            },
        )
    };
    let status = |key: &str| {
        inspect_or_confirm(
            &root,
            &EffectCommand::Status {
                namespace: "fixture".into(),
                key: key.into(),
            },
        )
        .unwrap()
    };
    let original = "former authority recorded the attempt";
    assert_eq!(import(&["old"], original).unwrap()["imported"], 1);
    assert_eq!(
        import(&["old"], "later snapshot").unwrap()["alreadyHeld"],
        1
    );
    assert_eq!(status("old"), json!({"state":"held","evidence":original}));
    let effect: ScriptEffect =
        serde_json::from_value(json!({"namespace":"fixture","keyField":"action"})).unwrap();
    for revision in [1, 2] {
        assert!(matches!(
            reserve(
                Some(&root),
                &effect,
                &json!({"action":"old","rev":revision})
            )
            .await,
            Err(EffectError::Held)
        ));
    }
    reserve(Some(&root), &effect, &json!({"action":"current"}))
        .await
        .unwrap();
    assert!(import(&["new", "current"], "transfer batch").is_err());
    assert_eq!(status("new")["state"], "absent");
}
