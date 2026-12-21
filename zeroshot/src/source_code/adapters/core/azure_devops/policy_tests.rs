use super::*;
use serde_json::json;

fn restriction(settings: Value) -> Configuration {
    Configuration {
        id: 1,
        revision: 1,
        is_enabled: true,
        is_blocking: true,
        kind: PolicyType {
            id: STRATEGY.into(),
        },
        settings,
    }
}

#[test]
fn push_restrictions_do_not_require_a_pr_evaluation() {
    assert!(repository_policy("2e26e725-8201-4edd-8bf5-978563c34a80"));
    assert!(!repository_policy(BUILD));
    assert!(!repository_policy("future-branch-policy"));
}

#[test]
fn chooses_a_strategy_allowed_by_every_blocking_configuration() {
    let one = restriction(json!({"allowSquash":true,"allowRebase":true}));
    let two = restriction(json!({"allowSquash":true}));
    assert_eq!(
        merge_strategy(&[one, two], &json!({"mergeStrategy":"rebase"})).ok(),
        Some("squash")
    );
    assert!(
        merge_strategy(
            &[
                restriction(json!({"allowRebase":true})),
                restriction(json!({"allowSquash":true}))
            ],
            &Value::Null
        )
        .is_err()
    );
    assert_eq!(
        merge_strategy(&[], &json!({"mergeStrategy":"rebaseMerge"})).ok(),
        Some("rebaseMerge")
    );
}

#[test]
fn failed_check_stays_visible_while_other_checks_change() {
    let mut result = Assessment {
        checks: SourceChecks::NotRequired,
        ready: true,
        human_gate: true,
        strategy: "squash",
    };
    result.record_check(SourceChecks::Pending);
    result.record_check(SourceChecks::Passed);
    assert_eq!(result.checks, SourceChecks::Pending);
    result.record_check(SourceChecks::Failed {
        diagnostic: "build 12".into(),
    });
    result.record_check(SourceChecks::Pending);
    assert!(matches!(result.checks, SourceChecks::Failed { .. }));
    assert!(!result.ready && !result.human_gate);
}
