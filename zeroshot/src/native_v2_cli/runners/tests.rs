use std::ffi::OsString;

use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::Value;

use super::*;
use crate::native_v2_cli::{ManagementResponse, NativeV2CliCommand, parse_native_v2_args};

const RUNNER: &str = "01a2c798-01f6-7746-857f-443fd702708b";
const RUN: &str = "01a2c798-01f6-7746-857f-443fd7027000";

fn parse(args: &[&str]) -> Result<RunnerCommand, Error> {
    let args = std::iter::once("runner").chain(args.iter().copied());
    let NativeV2CliCommand::Runner(command) = parse_native_v2_args(args.map(OsString::from))?
    else {
        panic!("expected a runner command");
    };
    Ok(command)
}

#[test]
fn registration_defaults_to_personal_online_only_and_never() {
    let command = parse(&["register", "  Laptop "]).assert_value();
    assert_eq!(
        command,
        RunnerCommand::Register {
            options: ManagementOptions {
                target: "platform".into(),
                json: false
            },
            name: "Laptop".into(),
            scope: "user".into(),
            allow_offline: false,
            lost_timeout_hours: LostTimeout(None)
        }
    );
    let command = parse(&[
        "register",
        "Lab",
        "--scope",
        "org",
        "--target",
        "dev",
        "--json",
        "--allow-offline",
        "--lost-timeout-hours",
        "8",
    ])
    .assert_value();
    assert!(matches!(command, RunnerCommand::Register {
        options: ManagementOptions {target, json: true}, scope,
        allow_offline:true, lost_timeout_hours: LostTimeout(Some(8)), ..
    } if scope == "org" && target == "dev"));
    for args in [
        &["register", " "][..],
        &["register", "tab\tname"],
        &["register", "X", "--scope", "local"],
    ] {
        assert!(parse(args).is_err());
    }
}

#[test]
fn timeout_is_explicit_for_updates_and_must_fit_a_positive_integer_or_never() {
    assert!(parse(&["set", RUNNER]).is_err());
    for invalid in ["-1", "0", "1.5", "always", "2147483648"] {
        assert!(parse(&["set", RUNNER, "--lost-timeout-hours", invalid]).is_err());
    }
    for (flag, expected) in [("1", Some(1)), ("never", None)] {
        let command = parse(&["set", RUNNER, "--lost-timeout-hours", flag]).assert_value();
        assert!(
            matches!(command, RunnerCommand::Set { lost_timeout_hours:LostTimeout(value), .. } if value == expected)
        );
    }
}

#[test]
fn exact_ids_and_explicit_confirmations_are_required() {
    assert!(parse(&["list", "--json"]).is_ok());
    assert!(parse(&["show", RUNNER]).is_ok());
    assert!(parse(&["show", "laptop"]).is_err());
    for (verb, id, flag) in [
        ("resolve", RUN, "--confirmed-stopped"),
        ("rotate", RUNNER, "--confirm"),
        ("revoke", RUNNER, "--confirm"),
    ] {
        assert!(parse(&[verb, id]).is_err());
        assert!(parse(&[verb, "laptop", flag]).is_err());
        assert!(parse(&[verb, id, flag, "--json"]).is_ok());
    }
}

fn response() -> ManagementResponse {
    ManagementResponse {
        origin: "https://example.org".into(),
        body: json!({"targetId":RUNNER, "expiresAt":"2026-01-01T00:00:00Z",
            "enrollmentCode":"ONE_USE", "token":"never-print"}),
    }
}

#[test]
fn only_enrollment_commands_receive_the_one_time_code() {
    let mut out = Vec::new();
    let id = Uuid::parse_str(RUNNER).assert_value();
    output::enrollment(response(), Some(id), false, &mut out).assert_value();
    let text = String::from_utf8(out).assert_value();
    let base = format!("zeroshot target serve --connect https://example.org --registration {id}");
    assert!(text.contains(&format!("{base} --enrollment-code ONE_USE --rotate")));
    assert!(text.contains("Omit --rotate"));
    assert_eq!(text.matches("ONE_USE").count(), 1);
    assert!(!text.contains("never-print"));
    assert!(text.ends_with(&format!("{base}\n")));
    let mut out = Vec::new();
    output::enrollment(response(), None, true, &mut out).assert_value();
    let value: Value = serde_json::from_slice(&out).assert_value();
    assert_eq!(value["enrollmentCode"], "ONE_USE");
    assert!(value.get("token").is_none());
}

#[test]
fn enrollment_rejects_malformed_or_misdirected_credentials_without_echoing_them() {
    let mut malicious_origin = response();
    malicious_origin.origin.push_str(";echo");
    let mut malformed = response();
    malformed.body["enrollmentCode"] = json!("ONE_USE$(echo)");
    for (reply, rotate) in [
        (malicious_origin, None),
        (malformed, None),
        (response(), Some(Uuid::parse_str(RUN).assert_value())),
    ] {
        let mut out = Vec::new();
        let Err(error) = output::enrollment(reply, rotate, false, &mut out) else {
            panic!("expected invalid receipt")
        };
        assert!(!format!("{error:?}").contains("ONE_USE"));
        assert!(out.is_empty());
    }
}

#[test]
fn new_and_rotated_registrations_can_both_be_waiting_for_a_connection() {
    let registry = output::Inventory::parse(json!({"enabled":true, "targets":[{
        "name":"Desk","targetId":RUNNER,"scope":"personal","online":false,
        "occupiedSlots":0,"queuedSlots":0,"allowOfflineSubmission":false
    }],"unresolved":[]}))
    .assert_value();
    let mut out = Vec::new();
    let id = Uuid::parse_str(RUNNER).assert_value();
    registry.render(Some(id), false, &mut out).assert_value();
    let text = String::from_utf8(out).assert_value();
    assert!(text.contains("awaiting connection"));
    assert!(!text.contains("Last seen"));
}

#[test]
fn inspect_capabilities_and_reservations_after_revocation() {
    let id = Uuid::parse_str(RUNNER).assert_value();
    let run = Uuid::parse_str(RUN).assert_value();
    let mut value = json!({"enabled":false, "targets":[{
        "name":"Desk","targetId":RUNNER,"scope":"personal","online":true,
        "occupiedSlots":2,"queuedSlots":4,"allowOfflineSubmission":true,
        "capabilities":{"slots":3,"history":true,"enrollmentCode":"never-print"},
        "lostRunTimeoutHours":1,"token":"never-print"
    }],"unresolved":[]});
    let mut out = Vec::new();
    let registry = output::Inventory::parse(value.clone()).assert_value();
    assert!(registry.target_for(run).is_err());
    registry.render(Some(id), false, &mut out).assert_value();
    let text = String::from_utf8(out).assert_value();
    assert!(text.contains("2/3"));
    assert!(text.contains("history: true"));
    assert!(!text.contains("never-print"));

    value["targets"] = json!([]);
    value["unresolved"] = json!([{"name":"Desk","targetId":RUNNER,"runId":RUN,"scope":"personal",
        "lostAt":"2026-01-01T00:00:00Z","failAt":null}]);
    let registry = output::Inventory::parse(value.clone()).assert_value();
    assert_eq!(registry.target_for(run).assert_value(), id);
    let mut out = Vec::new();
    registry.render(Some(id), true, &mut out).assert_value();
    assert_eq!(serde_json::from_slice::<Value>(&out).assert_value(), value);
    let mut out = Vec::new();
    output::Inventory::parse(value)
        .assert_value()
        .render(None, false, &mut out)
        .assert_value();
    let text = String::from_utf8(out).assert_value();
    assert!(text.contains(RUN));
    assert!(text.contains("never"));
}
