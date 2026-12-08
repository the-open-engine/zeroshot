use openengine_cluster_protocol::{NodeName, ProfileNode, RunProfileName};
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::json;

use super::*;
use crate::native_v2_cli::{BuiltinGraphTemplate, TemplateDelivery};

fn software_change(delivery: TemplateDelivery) -> GraphSpec {
    BuiltinGraphTemplate::SoftwareChange
        .materialize(delivery)
        .assert_value()
}

fn change(issue_number: &str) -> Value {
    json!({"task": "Fix it.", "issueNumber": issue_number})
}

#[test]
fn only_issue_urls_bound_from_the_caller_need_the_capability() {
    let graph = software_change(TemplateDelivery::PullRequest);
    for value in [
        "https://github.com/acme/api/issues/12",
        "https://acme.atlassian.net/browse/PAY-412",
        "https://linear.app/acme/issue/ENG-42/slug",
        "https://tenant.ghe.com/acme/api/issues/12",
        "https://ghe.example/install/acme/api/issues/12",
        "https://gitlab.example/install/acme/sub/api/-/issues/12",
        "https://gitlab.example/install/acme/sub/api/-/work_items/12",
        "https://forge.example/acme/api/issues/12",
    ] {
        assert!(carries_issue_url(&graph, &change(value)), "{value}");
    }
    // Numbers need no capability; other values are delivery's to check, since a step may
    // replace them before delivery reads them.
    for value in [
        "",
        "42",
        "0",
        "PAY-412",
        "https://jira.acme.com/browse/PAY-412",
    ] {
        assert!(!carries_issue_url(&graph, &change(value)), "{value}");
    }
    assert!(!carries_issue_url(&graph, &json!({"task": "Fix it."})));
}

#[test]
fn graphs_without_delivery_ignore_issue_like_input() {
    let graph = software_change(TemplateDelivery::None);
    assert!(!carries_issue_url(&graph, &change("not checked")));
}

#[test]
fn profiles_pass_their_declared_fields_to_deliveries() {
    let inner = software_change(TemplateDelivery::PullRequest);
    let url = change("https://linear.app/acme/issue/ENG-42");
    let profile = |body: Option<GraphNode>, initial_input: Option<PayloadType>| GraphSpec {
        root: GraphNode::Profile(ProfileNode {
            name: NodeName::new("change").assert_value(),
            profile: RunProfileName::new("change").assert_value(),
            write_bindings: Vec::new(),
            body: body.map(Box::new),
            initial_input,
        }),
        ..inner.clone()
    };
    let declared = profile(Some(inner.root.clone()), Some(inner.initial_input.clone()));
    assert!(carries_issue_url(&declared, &url));
    let PayloadType::Record { mut fields } = inner.initial_input.clone() else {
        panic!("software-change takes a record");
    };
    fields.retain(|name, _| name.as_str() != "issueNumber");
    let narrowed = profile(
        Some(inner.root.clone()),
        Some(PayloadType::Record { fields }),
    );
    assert!(!carries_issue_url(&narrowed, &url));
    assert!(carries_issue_url(&profile(None, None), &url));
}
