use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

use super::*;
use crate::native_v2_candidate::test_support::TestDirectory;

fn named(settings: Option<&str>) -> Result<bool, String> {
    let home = TestDirectory::new("antigravity-settings");
    if let Some(settings) = settings {
        let directory = home.child(".gemini/antigravity-cli");
        std::fs::create_dir_all(&directory).assert_value();
        std::fs::write(directory.join("settings.json"), settings).assert_value();
    }
    names_policy(home.path())
}

#[test]
fn settings_that_name_no_policy_leave_the_turn_unrestricted() {
    for settings in [
        None,
        Some("{}"),
        Some(r#"{"model":"Gemini","modelProvider":"gemini"}"#),
        // Deny rules and the sandbox keep applying under the grant.
        Some(r#"{"permissions":{"deny":["command(rm)"],"ask":[]},"enableTerminalSandbox":true}"#),
    ] {
        assert_eq!(named(settings), Ok(false), "{settings:?}");
    }
}

#[test]
fn each_policy_setting_keeps_antigravitys_own_behaviour() {
    for settings in [
        r#"{"toolPermission":"request-review"}"#,
        r#"{"agentMode":"plan"}"#,
        // The grant would approve the call without asking.
        r#"{"permissions":{"ask":["command(ls)"]}}"#,
    ] {
        assert_eq!(named(Some(settings)), Ok(true), "{settings}");
    }
}

#[test]
fn settings_that_cannot_be_read_are_reported_with_their_cause() {
    for settings in ["{", "[]", "null"] {
        let cause = named(Some(settings)).assert_error();
        assert!(cause.contains("settings.json: "), "{settings}: {cause}");
    }
    // Only a regular file is read: anything else could hold the turn.
    let home = TestDirectory::new("antigravity-settings");
    std::fs::create_dir_all(home.child(".gemini/antigravity-cli/settings.json")).assert_value();
    assert!(
        names_policy(home.path())
            .assert_error()
            .ends_with("not a regular file")
    );
}
