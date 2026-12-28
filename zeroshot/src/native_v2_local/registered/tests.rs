use super::*;
use openengine_cluster_testkit::assertions::AssertValue;

#[test]
fn registered_login_checks_the_runner_home_and_selected_provider() {
    let root = tempfile::tempdir().assert_value();
    let environment =
        BTreeMap::from([("CODEX_HOME".to_owned(), root.path().display().to_string())]);
    let openai = RuntimeLane::new("codex", "openai").assert_value();
    assert!(!configured_login(&openai, &environment));
    std::fs::write(
        root.path().join("auth.json"),
        r#"{"tokens":{"access_token":"secret","account_id":"user"}}"#,
    )
    .assert_value();
    assert!(configured_login(&openai, &environment));
    let other = RuntimeLane::new("codex", "openrouter").assert_value();
    assert!(!configured_login(&other, &environment));
}
