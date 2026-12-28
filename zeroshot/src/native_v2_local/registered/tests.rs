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

#[test]
fn copilot_login_uses_the_runner_account_for_the_selected_github_host() {
    let root = tempfile::tempdir().assert_value();
    let home = root.path().canonicalize().assert_value();
    let default = home.join(".copilot");
    std::fs::create_dir(&default).assert_value();
    let mut environment = BTreeMap::from([("HOME".to_owned(), home.display().to_string())]);
    let lane = RuntimeLane::new("copilot", "github").assert_value();
    assert!(!configured_login(&lane, &environment));
    std::fs::write(
        default.join("config.json"),
        r#"{"lastLoggedInUser":{"login":"runner","host":"https://github.com"}}"#,
    )
    .assert_value();
    assert!(configured_login(&lane, &environment));
    let other = RuntimeLane::new("copilot", "openai").assert_value();
    assert!(!configured_login(&other, &environment));

    environment.insert("COPILOT_HOME".to_owned(), home.display().to_string());
    assert!(!configured_login(&lane, &environment));
    std::fs::write(
        home.join("config.json"),
        r#"{"loggedInUsers":[{"login":" ","host":"github.com"},{"login":"runner","host":"company.ghe.com"}]}"#,
    )
    .assert_value();
    assert!(!configured_login(&lane, &environment));
    environment.insert("GH_HOST".to_owned(), "company.ghe.com".to_owned());
    assert!(configured_login(&lane, &environment));
    environment.insert("COPILOT_GH_HOST".to_owned(), "github.com".to_owned());
    assert!(!configured_login(&lane, &environment));
}

#[test]
fn copilot_login_recognizes_the_adapters_ambient_token_names() {
    let lane = RuntimeLane::new("copilot", "github").assert_value();
    for name in ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"] {
        let mut environment = BTreeMap::from([(name.to_owned(), "  ".to_owned())]);
        assert!(!configured_login(&lane, &environment));
        environment.insert(name.to_owned(), "fixture-token".to_owned());
        assert!(configured_login(&lane, &environment));
    }
}
