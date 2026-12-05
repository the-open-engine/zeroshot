//! What the editor's outcome handling authors, run through the engine's own reducer: later steps
//! and the run result read values whose failure the graph already handles.
use super::*;

/// What "Repeat until approved" authors: the author's failure ends the run before the reviewer
/// starts, and the rounds repeat until the reviewer accepts.
fn review_loop() -> Value {
    let errors = |name: &str| {
        json!({
            "kind":"in", "value":{"name":name,"source":"error","field":null},
            "labels":["crash","malformed","refusal","timeout"]
        })
    };
    let reviewer = json!({
        "kind":"verifier", "name":"reviewer", "worker":"reviewer@1",
        "instructions":"Review the work.", "input":record(json!({})), "output":{"kind":"null"},
        "inputBindings":[], "writeBindings":[], "attempts":1,
        "signals":{"verdict":["accepted","rejected"]},
        "diagnostic":record(json!({"feedback":{"type":{"kind":"string"},"required":true}}))
    });
    let author_result = json!({
        "kind":"choice", "name":"author_result", "state":record(json!({})),
        "branches":[{
            "when":errors("author"),
            "node":{"kind":"fail","name":"author_failed","reason":"worker_failed"}
        }],
        "otherwise":reviewer, "promotedStatePaths":[]
    });
    let review = json!({
        "kind":"loop", "name":"review", "state":record(json!({})),
        "body":seq("round", vec![worker("author"), author_result]),
        "until":{"kind":"any","guards":[
            {"kind":"in","value":{"name":"reviewer","source":"signal","field":"verdict"},"labels":["accepted"]},
            errors("reviewer")
        ]},
        "maxIterations":3, "promotedStatePaths":[]
    });
    let review_result = json!({
        "kind":"choice", "name":"review_result", "state":record(json!({})),
        "branches":[
            {"when":errors("reviewer"),"node":{"kind":"fail","name":"review_failed","reason":"review_failed"}},
            {
                "when":{"kind":"in","value":{"name":"review","source":"group","field":"terminated"},"labels":["exhausted"]},
                "node":{"kind":"fail","name":"review_exhausted","reason":"review_exhausted"}
            }
        ],
        "otherwise":seq("after_review", vec![done()]), "promotedStatePaths":[]
    });
    graph(vec![review, review_result])
}

#[tokio::test]
async fn run_result_reads_a_reviewed_step_whose_failure_already_ends_the_run() {
    let source = connect(review_loop(), "author", "done");
    let verified = verify(source.clone()).await;
    assert!(verified.is_ok(), "{verified:?}");
    // The loop's own failure route stays the only handling: nothing is authored beside it.
    assert!(!source.to_string().contains("on_error"));
    assert_eq!(
        source.pointer("/root/children/1/otherwise/children/0/bindings/0/target"),
        Some(&json!(["text"]))
    );

    // A decision after the source that watches another worker is no such guarantee, so the
    // editor still declines to choose the group's failure handling itself.
    let mut unhandled = review_loop();
    unhandled["root"]["children"][0]["body"]["children"][1]["branches"][0]["when"]["value"]["name"] =
        json!("reviewer");
    assert_action_error(
        unhandled,
        json!({
            "kind":"connect", "target":{"node":"done","input":"text"},
            "source":{"kind":"node_output","node":"author","channel":"out","path":["text"]}
        }),
        "configure its existing outcome handling explicitly",
    );
}

/// A decision that ends the run on every error of `name`, and otherwise goes on to `next`.
fn fails_on_error(name: &str, next: Value) -> Value {
    json!({
        "kind":"choice", "name":format!("{name}_result"), "state":record(json!({})),
        "branches":[{
            "when":{
                "kind":"in", "value":{"name":name,"source":"error","field":null},
                "labels":["crash","malformed","refusal","timeout"]
            },
            "node":{"kind":"fail","name":format!("{name}_failed"),"reason":"worker_failed"}
        }],
        "otherwise":next, "promotedStatePaths":[]
    })
}

fn rounds(name: &str, body: Vec<Value>) -> Value {
    json!({
        "kind":"loop", "name":name, "state":record(json!({})),
        "body":seq(&format!("{name}_round"), body),
        "until":null, "maxIterations":2, "promotedStatePaths":[]
    })
}

fn author_result_to_done(graph: Value) -> Result<Value, String> {
    action(
        graph,
        json!({
            "kind":"connect", "target":{"node":"done","input":"text"},
            "source":{"kind":"node_output","node":"author","channel":"out","path":["text"]}
        }),
    )
}

#[tokio::test]
async fn run_result_reads_a_step_that_fails_in_place_whatever_group_holds_it() {
    let handled = || vec![worker("author"), fails_on_error("author", worker("polish"))];
    let shapes = [
        (
            "a plain stage",
            graph(vec![seq("stage", handled()), done()]),
        ),
        (
            "a loop that repeats a set number of times, beside another",
            graph(vec![
                rounds("first", handled()),
                rounds("second", vec![worker("other")]),
                done(),
            ]),
        ),
        (
            "a loop inside a loop",
            graph(vec![
                rounds("outer", vec![rounds("inner", handled())]),
                done(),
            ]),
        ),
        (
            "a decision that comes later in the same stage",
            graph(vec![
                seq(
                    "stage",
                    vec![
                        worker("author"),
                        worker("between"),
                        fails_on_error("author", worker("polish")),
                    ],
                ),
                done(),
            ]),
        ),
    ];
    for (shape, source) in shapes {
        let connected = author_result_to_done(source);
        assert!(connected.is_ok(), "{shape}: {connected:?}");
        let connected = connected.assert_value();
        // The step's own failure route stays the only handling: nothing is authored beside it.
        assert!(!connected.to_string().contains("on_error"), "{shape}");
        let verified = verify(connected).await;
        assert!(verified.is_ok(), "{shape}: {verified:?}");
    }
}

/// Only the read step's failure leaves its value missing. A decision after its stage that ends the
/// run on that failure is enough, whatever its neighbours in the stage do; inside a parallel
/// group it is not, because the group's own failure still leaves the value conditional.
#[tokio::test]
async fn run_result_reads_a_step_of_a_stage_whose_failure_a_later_decision_ends_the_run_on() {
    let staged = |stage: Value| {
        graph(vec![
            stage,
            fails_on_error("author", seq("after", vec![done()])),
        ])
    };
    let connected = author_result_to_done(staged(seq(
        "stage",
        vec![worker("earlier"), worker("author")],
    )))
    .assert_value();
    assert!(!connected.to_string().contains("on_error"));
    let verified = verify(connected).await;
    assert!(verified.is_ok(), "{verified:?}");

    let parallel = json!({
        "kind":"par", "name":"stage", "state":record(json!({})), "join":{"kind":"all"},
        "branches":[worker("earlier"), worker("author")], "promotedStatePaths":[]
    });
    // Not taken as handled: the editor either authors a check for the whole group or refuses.
    let grouped = author_result_to_done(staged(parallel));
    assert!(
        grouped
            .as_ref()
            .map_or(true, |graph| graph.to_string().contains("on_error")),
        "{grouped:?}"
    );
}

#[tokio::test]
async fn run_result_reads_a_parallel_group_that_a_later_decision_fails_on_error() {
    let errors = |name: &str| {
        json!({
            "kind":"in", "value":{"name":name,"source":"error","field":null},
            "labels":["crash","malformed","refusal","timeout"]
        })
    };
    // Each branch returns its own field, so the group's `text` has one producer.
    let mut other = worker("other");
    other["output"] = record(json!({"note":{"type":{"kind":"string"},"required":true}}));
    let handled = || {
        vec![
            json!({
                "kind":"par", "name":"both", "state":record(json!({})),
                "branches":[worker("author"), other.clone()], "join":{"kind":"all"},
                "promotedStatePaths":[]
            }),
            json!({
                "kind":"choice", "name":"both_result", "state":record(json!({})),
                "branches":[{
                    "when":{"kind":"any","guards":[errors("author"), errors("other")]},
                    "node":{"kind":"fail","name":"both_failed","reason":"worker_failed"}
                }],
                "otherwise":worker("polish"), "promotedStatePaths":[]
            }),
        ]
    };
    let shapes = [
        ("a stage", graph(vec![seq("stage", handled()), done()])),
        ("a loop", graph(vec![rounds("again", handled()), done()])),
    ];
    for (shape, source) in shapes {
        let connected = action(
            source,
            json!({
                "kind":"connect", "target":{"node":"done","input":"text"},
                "source":{"kind":"node_output","node":"both","channel":"out","path":["text"]}
            }),
        );
        assert!(connected.is_ok(), "{shape}: {connected:?}");
        let verified = verify(connected.assert_value()).await;
        assert!(verified.is_ok(), "{shape}: {verified:?}");
    }
}

#[tokio::test]
async fn a_step_that_fails_in_place_inside_a_parallel_group_is_not_taken_as_handled() {
    let handled = || {
        seq(
            "handled",
            vec![worker("author"), fails_on_error("author", worker("polish"))],
        )
    };
    let beside = || seq("beside", vec![worker("other")]);
    let parallel = || {
        json!({
            "kind":"par", "name":"both", "state":record(json!({})),
            "branches":[handled(), beside()], "join":{"kind":"all"}, "promotedStatePaths":[]
        })
    };
    let explicitly = "configure its existing outcome handling explicitly";
    let shapes = [
        (
            "a parallel group",
            graph(vec![parallel(), done()]),
            explicitly,
        ),
        (
            "a parallel group in a loop",
            graph(vec![rounds("again", vec![parallel()]), done()]),
            explicitly,
        ),
        (
            "a parallel group in a stage",
            graph(vec![seq("stage", vec![parallel()]), done()]),
            explicitly,
        ),
    ];
    for (shape, source, refusal) in shapes {
        // The editor declines instead of returning a draft the graph check rejects.
        let connected = author_result_to_done(source);
        assert!(
            connected
                .as_ref()
                .is_err_and(|error| error.contains(refusal)),
            "{shape}: {connected:?}"
        );
    }
}

#[tokio::test]
async fn choice_outputs_reach_the_next_step_when_another_way_ends_the_run() {
    let mut router = worker("router");
    router["kind"] = json!("verifier");
    router["signals"] = json!({"kind":["billing","shipping","other"]});
    router["diagnostic"] = json!({"kind":"null"});
    let is = |label: &str| json!({"kind":"in","value":{"name":"router","source":"signal","field":"kind"},"labels":[label]});
    let route = json!({"kind":"choice","name":"route","state":record(json!({})),"branches":[
        {"when":is("billing"),"node":worker("billing")},
        {"when":is("shipping"),"node":worker("shipping")}
    ],"otherwise":{"kind":"fail","name":"unrouted","reason":"unrouted"},"promotedStatePaths":[]});
    let source = connect(
        graph(vec![router, route, worker("packet"), done()]),
        "route",
        "packet",
    );
    let verified = verify(source).await;
    assert!(verified.is_ok(), "{verified:?}");
    let verified = verified.assert_value();
    let routed = |kind: &str| {
        settled(
            "router",
            1,
            WorkerOutcome::Verifier {
                output: json!({"text":"route"}),
                signals: BTreeMap::from([(
                    FieldName::new("kind").assert_value(),
                    openengine_cluster_protocol::EnumLabel::new(kind).assert_value(),
                )]),
                diagnostic: Value::Null,
                artifacts: Vec::new(),
            },
        )
    };
    let reaches_packet = |result: &Reduction| {
        result.decisions.iter().any(|decision| matches!(decision, Decision::Dispatch { occurrence, .. } if occurrence.node.as_str() == "packet"))
    };
    for name in ["billing", "shipping"] {
        let result = reduce(
            &verified,
            &json!({}),
            &[routed(name), settled(name, 2, success(name))],
        );
        assert!(result.decisions.iter().any(|decision| matches!(decision, Decision::Dispatch { occurrence, input, .. } if occurrence.node.as_str() == "packet" && input == &json!({"text":name}))));
        let failed = reduce(
            &verified,
            &json!({}),
            &[
                routed(name),
                settled(
                    name,
                    2,
                    WorkerOutcome::declared_failure(WorkerErrorCode::Crash),
                ),
            ],
        );
        assert!(matches!(
            failed.terminal,
            Some(TerminalProjection::Failed { .. })
        ));
        assert!(!reaches_packet(&failed));
    }
    let unrouted = reduce(&verified, &json!({}), &[routed("other")]);
    assert!(matches!(
        unrouted.terminal,
        Some(TerminalProjection::Failed { .. })
    ));
    assert!(!reaches_packet(&unrouted));
}
