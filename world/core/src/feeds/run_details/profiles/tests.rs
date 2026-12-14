use super::*;
use serde_json::json;

#[test]
fn checkout_projects_parallel_reviews_delivery_and_each_repair_path() {
    // The shape of a change graph: a worker, two parallel reviews, delivery, and retries that
    // return to the worker. Its own copy, so editing this repository's workflow cannot fail it.
    let fail = |name: &str| json!({"kind":"fail","name":name});
    let retry = |name: &str, body: &str| json!({"kind":"map","name":name,"maxItems":1,"over":{"source":"state","path":["continueItems"]},"body":fail(body)});
    let delivery = json!({"kind":"seq","name":"pull_request_delivery","children":[
        {"kind":"verifier","name":"deliver","worker":"builtin.git-delivery.pr@2"},
        {"kind":"choice","name":"delivery_result","branches":[
            {"when":{},"node":fail("delivery_failed")},
            {"when":{},"node":retry("delivery_retry","delivery_retry_invalid")}
        ],"otherwise":{"kind":"succeed","name":"done"}}
    ]});
    let reviews = json!({"kind":"seq","name":"reviews","children":[
        {"kind":"par","name":"parallel_reviews","join":{"kind":"all"},"branches":[
            {"kind":"verifier","name":"interaction"},
            {"kind":"verifier","name":"architecture"}
        ]},
        {"kind":"choice","name":"review_result","branches":[
            {"when":{},"node":fail("review_failed")},
            {"when":{},"node":delivery}
        ],"otherwise":retry("review_retry","review_retry_invalid")}
    ]});
    let graph = json!({"root":{"kind":"seq","name":"run","children":[
        {"kind":"loop","name":"change_loop","maxIterations":16384,"body":{"kind":"seq","name":"change_iteration","children":[
            {"kind":"step","name":"worker","instructions":"private prompt"},
            {"kind":"choice","name":"worker_result","branches":[{"when":{},"node":fail("worker_failed")}],"otherwise":reviews}
        ]}},
        fail("change_attempts_exhausted")
    ]}});
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(".zeroshot/profiles/zeroshot-world-change");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("graph.json"), graph.to_string()).unwrap();
    let mut entry = json!({"repoRoot":root.path(),"checkoutRoot":root.path()});
    discover(&mut entry);
    let p = entry["graphProfiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "zeroshot-world-change")
        .unwrap();
    assert!(!p.to_string().contains("instructions"));
    let typed: GraphProfile = serde_json::from_value(p.clone()).unwrap();
    let nodes = typed
        .nodes
        .iter()
        .map(|n| (n.name.as_str(), n.stage, n.kind.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        nodes,
        [
            ("worker", 0, "step"),
            ("interaction", 1, "verifier"),
            ("architecture", 1, "verifier"),
            ("deliver", 2, "delivery")
        ]
    );
    let edges = typed
        .edges
        .iter()
        .map(|e| (e.from.as_str(), e.to.as_str(), e.r#loop.unwrap_or(false)))
        .collect::<Vec<_>>();
    assert_eq!(
        edges,
        [
            ("architecture", "deliver", false),
            ("architecture", "worker", true),
            ("deliver", "worker", true),
            ("interaction", "deliver", false),
            ("interaction", "worker", true),
            ("worker", "architecture", false),
            ("worker", "interaction", false),
        ]
    );
}

#[test]
fn choice_does_not_cross_link_adjacent_stages_or_continue_after_a_terminal() {
    let work = |name: &str| json!({"kind":"step","name":name});
    let root = json!({"kind":"seq","children":[
        work("start"),
        {"kind":"choice","branches":[
            {"when":{},"node":{"kind":"seq","children":[work("a"),work("b")]}},
            {"when":{},"node":{"kind":"seq","children":[work("c"),{"kind":"fail"}]}}
        ],"otherwise":work("fallback")},
        work("end")
    ]});
    let mut edges = Edges::new();
    flow(&root, &mut edges).unwrap();
    assert_eq!(
        edges,
        BTreeSet::from([
            ("start", "a", false),
            ("start", "c", false),
            ("start", "fallback", false),
            ("a", "b", false),
            ("b", "end", false),
            ("fallback", "end", false)
        ])
    );
}

#[test]
fn invalid_oversized_and_linked_profiles_do_not_hide_another_checkout_graph() {
    let root = tempfile::tempdir().unwrap();
    let profiles = root.path().join(".zeroshot/profiles");
    let path = |name: &str| {
        let dir = profiles.join(name);
        fs::create_dir_all(&dir).unwrap();
        dir.join("graph.json")
    };
    let valid = json!({"root":{"kind":"step","name":"writer","instructions":"private prompt"}});
    fs::write(path("bad"), "{").unwrap();
    fs::File::create(path("too-large"))
        .unwrap()
        .set_len(FILE_LIMIT + 1)
        .unwrap();
    fs::write(path("valid"), valid.to_string()).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(path("valid"), path("linked")).unwrap();
        std::os::unix::fs::symlink(profiles.join("valid"), profiles.join("dirlink")).unwrap();
    }
    let mut entry = json!({"repoRoot":root.path(),"checkoutRoot":null});
    discover(&mut entry);
    assert!(entry.get("graphProfiles").is_none());
    entry.as_object_mut().unwrap().remove("checkoutRoot");
    discover(&mut entry);
    assert_eq!(entry["graphProfiles"].as_array().unwrap().len(), 1);
    assert_eq!(entry["graphProfiles"][0]["name"], "valid");
    assert!(!entry.to_string().contains("private prompt"));
}

#[test]
fn admitted_definition_matches_normalized_authored_graph_but_not_a_different_worker() {
    let source = json!({"root":{"name":"edit","kind":"step","worker":"a",
        "input":{"kind":"enum","values":["red","blue"]}}});
    let mut admitted = json!({"root":{"worker":"a","kind":"step","name":"edit",
        "instructions":null,"input":{"kind":"enum","values":["blue","red"]}}});
    assert_eq!(graph_id(&source), graph_id(&admitted));
    admitted["root"]["worker"] = json!("b");
    assert_ne!(graph_id(&source), graph_id(&admitted));
}
