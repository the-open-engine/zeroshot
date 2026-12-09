use super::*;
use openengine_cluster_protocol::PayloadType;
use crate::native_v2_issue_delivery::{
    ISSUE_DELIVERY_WORKER_REF, issue_input_schema, issue_result_schema,
};

fn issue_node(name: &str) -> Value {
    json!({"kind":"verifier","name":name,"worker":ISSUE_DELIVERY_WORKER_REF,
        "input":issue_input_schema().unwrap(),"output":issue_result_schema().unwrap(),"signals":{},"diagnostic":{"kind":"null"},
        "inputBindings":[{"target":["issues"],"value":{"source":"state","path":["issues"]}}],"writeBindings":[],"attempts":1})
}
fn issue_graph(children: Vec<Value>) -> GraphSpec {
    let mut graph = graph(children);
    graph.initial_input = issue_input_schema().unwrap();
    if let GraphNode::Seq(root) = &mut graph.root {
        root.state = graph.initial_input.clone();
    }
    graph
}
fn runtime(names: &[&str]) -> RuntimePlan {
    RuntimePlan::new(
        openengine_cluster_protocol::RuntimeLane::new("codex", "openai").unwrap(),
        run_size("medium"),
        names
            .iter()
            .map(|name| {
                (
                    named(name),
                    serde_json::from_value(json!({"kind":"issue_delivery"})).unwrap(),
                )
            })
            .collect(),
    )
}
fn issue_submission(graph: GraphSpec, runtime: RuntimePlan) -> RunSubmission {
    let mut submission = submission(graph, runtime.nodes().clone());
    submission.runtime = runtime;
    submission.initial_input = json!({"issues":[]});
    submission.source = Some(
        serde_json::from_value(json!({
            "repository":"acme/project","branch":"main",
            "revision":"0123456789abcdef0123456789abcdef01234567",
            "remote":{"url":"https://github.com/acme/project.git",
                "forge":{"provider":"source.github","repository":"acme/project"}}
        }))
        .unwrap(),
    );
    submission
}
#[tokio::test]
async fn several_issue_nodes_are_not_delivery_and_are_not_workspace_writers() {
    let graph = issue_graph(vec![
        issue_node("first"),
        issue_node("second"),
        succeed("done"),
    ]);
    let runtime = runtime(&["first", "second"]);
    NativeV2Admission
        .validate_profile(&graph, &runtime, DeliveryPolicy::Optional)
        .await
        .unwrap();
    let error = NativeV2Admission
        .validate_profile(&graph, &runtime, DeliveryPolicy::Required)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        NativeV2AdmissionError::DeliveryNodeCount { found: 0, .. }
    ));
    let admitted = NativeV2Admission
        .admit(issue_submission(graph, runtime))
        .await
        .unwrap();
    assert!(super::super::validation::writer_nodes(&admitted).is_empty());
}
#[tokio::test]
async fn issue_nodes_are_allowed_after_git_and_comment_delivery() {
    for comment in [false, true] {
        let (mut graph, mut runtime) = if comment {
            let submission = super::comments::comment_submission();
            (submission.graph, submission.runtime)
        } else {
            (
                issue_graph(vec![
                    delivery_verifier("deliver", DeliveryMode::Push),
                    succeed("done"),
                ]),
                RuntimePlan::new(
                    openengine_cluster_protocol::RuntimeLane::new("codex", "openai").unwrap(),
                    run_size("medium"),
                    BTreeMap::from([(named("deliver"), delivery_binding())]),
                ),
            )
        };
        let GraphNode::Seq(root) = &mut graph.root else {
            panic!()
        };
        if comment {
            let openengine_cluster_protocol::PayloadType::Record { fields } = &mut root.state
            else {
                panic!()
            };
            let PayloadType::Record { fields: new } = issue_input_schema().unwrap() else {
                panic!()
            };
            fields.extend(new);
        }
        let mut children = root.children.as_slice().to_vec();
        children.insert(1, serde_json::from_value(issue_node("issues")).unwrap());
        root.children = openengine_cluster_protocol::NonEmptyVec::new(children).unwrap();
        runtime.nodes_mut().insert(
            named("issues"),
            serde_json::from_value(json!({"kind":"issue_delivery"})).unwrap(),
        );
        NativeV2Admission
            .validate_profile(&graph, &runtime, DeliveryPolicy::Required)
            .await
            .unwrap();
    }
}
#[tokio::test]
async fn issue_nodes_can_be_mapped_and_repeated_and_do_not_accept_agent_instructions() {
    let mut base = issue_graph(vec![issue_node("issues"), succeed("done")]);
    let PayloadType::Record { fields } = &mut base.initial_input else {
        panic!()
    };
    fields.insert(
        openengine_cluster_protocol::FieldName::new("items").unwrap(),
        openengine_cluster_protocol::RecordField {
            value_type: PayloadType::Array {
                items: Box::new(PayloadType::Null),
            },
            required: true,
        },
    );
    if let GraphNode::Seq(root) = &mut base.root {
        root.state = base.initial_input.clone();
    }
    let state = serde_json::to_value(base.initial_input.clone()).unwrap();
    let body = json!({"kind":"seq","name":"body","state":state,"children":[issue_node("issues")],"promotedStatePaths":[]});
    for group in [
        json!({"kind":"loop","name":"repeated","state":state,"body":body,"maxIterations":2,"promotedStatePaths":[]}),
        json!({"kind":"map","name":"mapped","state":state,"body":body,"over":{"source":"state","path":["items"]},"maxItems":2,"promotedStatePaths":[]}),
    ] {
        let graph = issue_graph(vec![group, succeed("done")]);
        let mut graph = graph;
        graph.initial_input = base.initial_input.clone();
        if let GraphNode::Seq(root) = &mut graph.root {
            root.state = base.initial_input.clone();
        }
        NativeV2Admission
            .validate_profile(&graph, &runtime(&["issues"]), DeliveryPolicy::Optional)
            .await
            .unwrap();
    }
    let mut invalid = base;
    if let GraphNode::Seq(root) = &mut invalid.root {
        if let GraphNode::Verifier(node) = &mut root.children.as_mut_slice()[0] {
            node.instructions =
                Some(openengine_cluster_protocol::NodeInstructions::new("mutate").unwrap());
        }
    }
    assert!(
        NativeV2Admission
            .validate_profile(&invalid, &runtime(&["issues"]), DeliveryPolicy::Optional)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn nullable_optional_keys_can_be_bound_from_unchanged_run_input() {
    let mut graph = issue_graph(vec![issue_node("issues"), succeed("done")]);
    let mut input = serde_json::to_value(issue_input_schema().unwrap()).unwrap();
    for key in [
        "title",
        "body",
        "labels",
        "removeLabels",
        "comments",
        "close",
    ] {
        input["fields"]["issues"]["type"]["items"]["fields"][key]["type"] = json!({"kind":"null"});
    }
    graph.initial_input = serde_json::from_value(input.clone()).unwrap();
    if let GraphNode::Seq(root) = &mut graph.root {
        root.state = graph.initial_input.clone();
        if let GraphNode::Verifier(node) = &mut root.children.as_mut_slice()[0] {
            node.input = graph.initial_input.clone();
        }
    }
    let mut submission = issue_submission(graph, runtime(&["issues"]));
    submission.initial_input = json!({"issues":[{"url":"https://github.com/acme/project/issues/1","title":null,"body":null,"labels":null,"removeLabels":null,"comments":null,"close":null}]});
    let admitted = NativeV2Admission.admit(submission.clone()).await.unwrap();
    assert_eq!(admitted.initial_input, submission.initial_input);
}

#[test]
fn uniform_agent_connections_do_not_replace_issue_forge_connections() {
    let graph = issue_graph(vec![issue_node("issues"), succeed("done")]);
    let uniform = serde_json::from_value(json!({"harness":"codex","provider":"openai",
        "model":"provider-model", "connections":{"openai":["OPENAI_API_KEY"]}}))
    .unwrap();
    let runtime =
        crate::native_v2_runtime_config::expand_uniform(uniform, &graph, Default::default());
    assert!(
        matches!(runtime.nodes().get(&named("issues")),Some(NodeRuntimeBinding::IssueDelivery {max_issues:10,destinations:None,connections}) if connections.is_empty())
    );
    assert!(runtime.lanes().is_empty());
}

#[tokio::test]
async fn a_source_without_a_remote_files_on_github_com() {
    for (destination, accepted) in [
        (None, true),
        (Some("https://github.com/acme/roadmap"), true),
        (Some("https://forge.example/acme/roadmap"), false),
    ] {
        let mut runtime = runtime(&["issues"]);
        if let Some(NodeRuntimeBinding::IssueDelivery { destinations, .. }) =
            runtime.nodes_mut().get_mut(&named("issues"))
        {
            *destinations = destination.map(|url| vec![url.to_owned()]);
        }
        let graph = issue_graph(vec![issue_node("issues"), succeed("done")]);
        let mut submission = issue_submission(graph, runtime);
        submission.source.as_mut().unwrap().remote = None;
        assert_eq!(NativeV2Admission.admit(submission).await.is_ok(), accepted);
    }
}

#[tokio::test]
async fn gitlab_route_words_are_admitted_as_repository_and_subgroup_names() {
    for repository in [
        "acme/issues",
        "issues/project",
        "acme/pull",
        "acme/merge_requests",
        "acme/commit",
        "engineering/issues/project",
        "engineering/commit/project",
    ] {
        for explicit in [false, true] {
            let mut runtime = runtime(&["issues"]);
            let url = format!("https://forge.example/prefix/{repository}");
            if explicit {
                if let NodeRuntimeBinding::IssueDelivery { destinations, .. } =
                    runtime.nodes_mut().get_mut(&named("issues")).unwrap()
                {
                    *destinations = Some(vec![url.clone()]);
                }
            }
            let mut submission = issue_submission(
                issue_graph(vec![issue_node("issues"), succeed("done")]),
                runtime,
            );
            submission.source = Some(serde_json::from_value(json!({
                "repository":repository,"branch":"main","revision":"0123456789abcdef0123456789abcdef01234567",
                "remote":{"url":format!("{url}.git"),"forge":{"provider":"source.gitlab","repository":repository,"baseUrl":"https://forge.example/prefix"}}
            })).unwrap());
            NativeV2Admission.admit(submission).await.unwrap();
        }
    }
}

#[tokio::test]
async fn independent_issue_nodes_require_destinations_and_keep_credentials_in_one_connection() {
    let mut submission = issue_submission(
        issue_graph(vec![issue_node("file"), succeed("done")]),
        runtime(&["file"]),
    );
    submission.source = None;
    let binding = |dest: Value, keys: Value| {
        serde_json::from_value(
            json!({"kind":"issue_delivery","destinations":dest,"connections":keys}),
        )
        .unwrap()
    };
    let keys =
        json!({"bugs":["RESOURCE_PROVIDER","RESOURCE_BASE_URL","JIRA_EMAIL","JIRA_API_TOKEN"]});
    for dest in [
        json!(["https://acme.atlassian.net/projects/OPS"]),
        json!([]),
    ] {
        submission
            .runtime
            .nodes_mut()
            .insert(named("file"), binding(dest, keys.clone()));
        assert!(
            delivery_credential_destinations(&submission)
                .unwrap()
                .is_empty()
        );
        NativeV2Admission.admit(submission.clone()).await.unwrap();
    }
    for (dest, keys) in [
        (Value::Null, keys.clone()),
        (
            json!(["https://token@example.com/projects/OPS"]),
            keys.clone(),
        ),
        (
            json!(["https://acme.atlassian.net/projects/OPS"]),
            json!({"bugs":["RESOURCE_PROVIDER","RESOURCE_BASE_URL"],"other":["JIRA_API_TOKEN"]}),
        ),
    ] {
        submission
            .runtime
            .nodes_mut()
            .insert(named("file"), binding(dest, keys));
        assert!(NativeV2Admission.admit(submission.clone()).await.is_err());
    }
}
