//! Structural diagnostics use the same offline reader for every file-taking entry point.
use super::{Fixture, run_directories, success};
use serde_json::{Value, json};
use std::{collections::BTreeSet, process::Output};

fn read(fixture: &Fixture, file: &str) -> Value {
    serde_json::from_slice(&std::fs::read(fixture.root.path(file)).unwrap()).unwrap()
}

fn diagnostic(output: &Output) -> Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let value: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(value["schema"], "zeroshot.error/v1");
    assert_eq!(value["kind"], "invalid_request");
    value
}

fn paths(value: &Value) -> BTreeSet<(String, String, Option<String>)> {
    value["details"]["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| {
            (
                error["fileKind"].as_str().unwrap().to_owned(),
                error["path"].to_string(),
                error["node"].as_str().map(str::to_owned),
            )
        })
        .collect()
}

async fn script_target(
    fixture: &Fixture,
    name: &str,
    supported: bool,
) -> tokio::task::JoinHandle<()> {
    use openengine_cluster_protocol::{
        TargetAuthentication, TargetDiscoveryDocument, TARGET_DISCOVERY_PATH,
    };
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut document = TargetDiscoveryDocument::direct(TargetAuthentication::None);
    if supported {
        document = document.with_script_bindings().with_postmortem_runtime();
    }
    let body = serde_json::to_string(&document).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        // Registration and eight validations (script/explicit, step/verifier, inline/saved).
        for _ in 0..9 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut headers = BufReader::new(&mut stream).lines();
            let request = headers.next_line().await.unwrap().unwrap();
            assert_eq!(request, format!("GET {TARGET_DISCOVERY_PATH} HTTP/1.1"));
            while !headers.next_line().await.unwrap().unwrap().is_empty() {}
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    success(
        &fixture
            .command(&["target", "add", name, "--url", &origin, "--direct"])
            .output()
            .unwrap(),
    );
    server
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn validation_checks_target_script_discovery_without_execution() {
    let fixture = Fixture::new();
    let targets = [
        script_target(&fixture, "supported", true).await,
        script_target(&fixture, "unsupported", false).await,
    ];
    let original_graph = read(&fixture, "graph.json");
    let original_runtime = read(&fixture, "runtime.json");
    let script_marker = fixture.root.path("script-executed");
    let mut mismatches = Vec::new();
    for kind in ["step", "verifier"] {
        let mut graph = original_graph.clone();
        graph["root"]["children"][0]["kind"] = json!(kind);
        if kind == "verifier" {
            graph["root"]["children"][0]["signals"] = json!({});
            graph["root"]["children"][0]["diagnostic"] = json!({"kind":"null"});
        }
        for (script, marker) in [
            (false, None),
            (true, Some("openengine.script-bindings/v1")),
            (false, Some("openengine.postmortem-runtime/v1")),
        ] {
            let mut graph = graph.clone();
            let mut runtime = original_runtime.clone();
            if script {
                graph["root"]["children"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("instructions");
                runtime["nodes"]["worker"] = json!({"kind":"script", "command":[
                    "node", "-e", format!(
                        "require('node:fs').writeFileSync({}, 'executed')",
                        json!(script_marker)
                    )
                ]});
            } else if marker.is_some() {
                runtime["globalAgents"] =
                    json!({"postmortem":{"runtime":{"kind":"agent","model":"separate"}}});
            }
            fixture.write("graph.json", &graph);
            fixture.write("runtime.json", &runtime);
            success(
                &fixture
                    .command(&["profile", "set", "placement", "--graph"])
                    .arg(fixture.root.path("graph.json"))
                    .arg("--runtime-config")
                    .arg(fixture.root.path("runtime.json"))
                    .output()
                    .unwrap(),
            );
            for saved in [false, true] {
                for target in [None, Some("supported"), Some("unsupported")] {
                    let mut command = if saved {
                        let mut command = fixture.command(&[
                            "run",
                            "--title",
                            "Validate placement",
                            "--profile",
                            "local:placement",
                            "--validate-only",
                            "--input",
                        ]);
                        command.arg(fixture.root.path("input.json"));
                        command
                    } else {
                        fixture.run_command_with("finish", false, &["--validate-only"])
                    };
                    if let Some(target) = target {
                        command.args(["--target", target]);
                    }
                    // Local environment hooks are supported only on Linux and macOS.
                    if cfg!(any(target_os = "linux", target_os = "macos")) || target.is_some() {
                        fixture.write(
                            "environment.json",
                            &json!({
                                "setup":"echo executed > setup-executed",
                                "startup":"echo executed > startup-executed",
                                "teardown":"echo executed > teardown-executed"
                            }),
                        );
                        command
                            .arg("--environment")
                            .arg(fixture.root.path("environment.json"));
                    }
                    let output = command.env_remove("OPENAI_API_KEY").output().unwrap();
                    let context =
                        format!("{kind}, script={script}, saved={saved}, target={target:?}");
                    if let (Some(expected), Some("unsupported")) = (marker, target) {
                        let mismatch = output.status.code() != Some(1)
                            || !output.stdout.is_empty()
                            || !String::from_utf8_lossy(&output.stderr).contains(expected);
                        mismatches.extend(mismatch.then(|| format!("{context}: {output:?}")));
                    } else {
                        success(&output);
                        assert_eq!(
                            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
                            json!({"valid":true}),
                            "{context}"
                        );
                    }
                    assert!(run_directories(&fixture).is_empty(), "{context}");
                    assert!(!script_marker.exists(), "{context}");
                    for marker in [
                        "setup-executed",
                        "startup-executed",
                        "teardown-executed",
                        "mutation.txt",
                    ] {
                        assert!(
                            !fixture.workspace.join(marker).exists(),
                            "{context}: {marker}"
                        );
                    }
                }
            }
        }
    }
    for target in targets {
        tokio::time::timeout(std::time::Duration::from_secs(5), target)
            .await
            .unwrap()
            .unwrap();
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

fn graph_errors(fixture: &Fixture, graph: &Value, expected: &[(Value, Option<&str>)]) {
    fixture.write("graph.json", graph);
    let value = diagnostic(
        &fixture
            .run_command_with(
                "finish",
                false,
                &["--validate-only", "--target", "unregistered"],
            )
            .env("ZEROSHOT_ERROR_FORMAT", "json")
            .output()
            .unwrap(),
    );
    assert_eq!(value["code"], "json.invalid");
    assert_eq!(value["details"]["truncated"], false);
    let expected_paths = expected
        .iter()
        .map(|(path, node)| ("graph".into(), path.to_string(), node.map(str::to_owned)))
        .collect();
    assert_eq!(paths(&value), expected_paths, "{value}");
    let human = fixture
        .run_command("finish", false)
        .arg("--validate-only")
        .output()
        .unwrap();
    let text = String::from_utf8(human.stderr).unwrap();
    for (path, node) in expected {
        let field = path.as_array().unwrap().last().unwrap().as_str().unwrap();
        assert!(text.contains(&format!("missing field `{field}`")), "{text}");
        if let Some(node) = node {
            assert!(text.contains(&format!("node {node}")), "{text}");
        }
    }
}

#[test]
fn definition_files_traverse_nullable_enum_references_and_preserve_ambiguity() {
    let fixture = Fixture::new();
    let original = read(&fixture, "graph.json");
    let runtime = read(&fixture, "runtime.json");
    let worker = original["root"]["children"][0].clone();
    let mut verifier = worker.clone();
    verifier["kind"] = json!("verifier");
    verifier["name"] = json!("pause");
    verifier["worker"] = json!("agent.pause@1");
    verifier["signals"] = json!({});
    verifier["diagnostic"] = json!({"kind":"null"});
    let mut choice = original["root"]["children"][1].clone();
    let success_node = choice["otherwise"].take();
    choice["otherwise"] = verifier;
    let mut choice_graph = original.clone();
    choice_graph["root"]["children"] = json!([worker, choice, success_node]);
    let mut choice_runtime = runtime.clone();
    choice_runtime["nodes"]["pause"] = runtime["nodes"]["worker"].clone();
    let mut loop_graph = original.clone();
    loop_graph["root"]["children"][0] = json!({
        "kind":"loop", "name":"repeat", "state":{"kind":"null"},
        "promotedStatePaths":[], "maxIterations":1, "body":worker,
        "until":original["root"]["children"][1]["branches"][0]["when"]
    });
    for (valid, bindings, pointer, prefix, fields, node, common) in [
        (
            choice_graph,
            choice_runtime,
            "/root/children/1/otherwise",
            json!(["root", "children", 1, "otherwise"]),
            ["attempts", "diagnostic"],
            "pause",
            vec!["kind", "name"],
        ),
        (
            loop_graph,
            runtime,
            "/root/children/0/until",
            json!(["root", "children", 0, "until"]),
            ["value", "labels"],
            "repeat",
            vec!["kind"],
        ),
    ] {
        fixture.write("runtime.json", &bindings);
        fixture.write("graph.json", &valid);
        success(
            &fixture
                .run_command("finish", false)
                .arg("--validate-only")
                .output()
                .unwrap(),
        );
        let mut malformed = valid.clone();
        for field in fields {
            malformed
                .pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(field);
        }
        let mut sibling = worker.clone();
        sibling["name"] = json!("sibling");
        sibling.as_object_mut().unwrap().remove("worker");
        for with_sibling in [false, true] {
            let mut graph = malformed.clone();
            let mut expected: Vec<_> = fields
                .iter()
                .map(|field| {
                    let mut path = prefix.as_array().unwrap().clone();
                    path.push(json!(field));
                    (json!(path), Some(node))
                })
                .collect();
            if with_sibling {
                let children = graph["root"]["children"].as_array_mut().unwrap();
                expected.push((
                    json!(["root", "children", children.len(), "worker"]),
                    Some("sibling"),
                ));
                children.push(sibling.clone());
            }
            graph_errors(&fixture, &graph, &expected);
        }
        for optional in [None, Some(Value::Null), Some(json!({}))] {
            let mut graph = valid.clone();
            let (parent, field) = pointer.rsplit_once('/').unwrap();
            let object = graph.pointer_mut(parent).unwrap().as_object_mut().unwrap();
            object.remove(field);
            if let Some(value) = &optional {
                object.insert(field.into(), value.clone());
            }
            let mut expected = Vec::new();
            if optional.as_ref().is_some_and(Value::is_object) {
                for field in &common {
                    let mut path = prefix.as_array().unwrap().clone();
                    path.push(json!(field));
                    expected.push((json!(path), (node == "repeat").then_some(node)));
                }
            } else {
                if field == "otherwise" {
                    // An omitted fallback is valid when the explicit branches cover every route.
                    let success_node = graph["root"]["children"]
                        .as_array_mut()
                        .unwrap()
                        .pop()
                        .unwrap();
                    let choice = &mut graph["root"]["children"][1];
                    let condition = choice["branches"][0]["when"].clone();
                    choice["branches"].as_array_mut().unwrap().push(json!({
                        "when":{"kind":"not","guard":condition}, "node":success_node
                    }));
                }
                let mut bindings = bindings.clone();
                bindings["nodes"].as_object_mut().unwrap().remove("pause");
                fixture.write("runtime.json", &bindings);
                fixture.write("graph.json", &graph);
                success(
                    &fixture
                        .run_command("finish", false)
                        .arg("--validate-only")
                        .output()
                        .unwrap(),
                );
            }
            let children = graph["root"]["children"].as_array_mut().unwrap();
            expected.push((
                json!(["root", "children", children.len(), "worker"]),
                Some("sibling"),
            ));
            children.push(sibling.clone());
            graph_errors(&fixture, &graph, &expected);
        }
    }
    assert!(run_directories(&fixture).is_empty());
}

#[test]
#[cfg(unix)]
fn definition_files_preserve_stream_inputs() {
    use std::io::Write;
    use std::process::Stdio;

    let fixture = Fixture::new();
    let graph = read(&fixture, "graph.json");
    let exact = read(&fixture, "runtime.json");
    let uniform = json!({"harness":"codex", "provider":"openai", "model":"provider-model"});
    fixture.write("uniform.json", &uniform);
    for (flag, value) in [
        ("--graph", graph),
        ("--runtime-config", exact),
        ("--uniform-runtime-config", uniform),
    ] {
        for validate_only in [false, true] {
            let mut command = if validate_only {
                fixture.command(&["run", "--title", "Stream definition", "--validate-only"])
            } else {
                fixture.command(&["profile", "set", "stream"])
            };
            command.arg("--graph").arg(if flag == "--graph" {
                std::path::PathBuf::from("/dev/stdin")
            } else {
                fixture.root.path("graph.json")
            });
            let runtime_flag = if flag == "--uniform-runtime-config" {
                flag
            } else {
                "--runtime-config"
            };
            command.arg(runtime_flag).arg(if flag == "--graph" {
                fixture.root.path("runtime.json")
            } else {
                std::path::PathBuf::from("/dev/stdin")
            });
            if validate_only {
                command.arg("--input").arg(fixture.root.path("input.json"));
            }
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&serde_json::to_vec(&value).unwrap())
                .unwrap();
            success(&child.wait_with_output().unwrap());
        }
    }
    assert!(run_directories(&fixture).is_empty());
}

#[test]
fn definition_files_report_common_fields_with_invalid_nullable_tags() {
    let fixture = Fixture::new();
    let original = read(&fixture, "graph.json");
    success(
        &fixture
            .run_command("finish", false)
            .arg("--validate-only")
            .output()
            .unwrap(),
    );
    for field in ["otherwise", "body"] {
        for tag in [json!("succeeed"), Value::Null, json!(false), json!(23)] {
            for with_sibling in [false, true] {
                let mut graph = original.clone();
                if field == "body" {
                    graph["root"]["children"][1] = json!({
                        "kind":"profile", "name":"nested", "profile":"saved",
                        "body":original["root"]["children"][1]["otherwise"]
                    });
                }
                let node = &mut graph["root"]["children"][1][field];
                node["kind"] = tag.clone();
                node.as_object_mut().unwrap().remove("name");
                let mut expected = vec![(json!(["root", "children", 1, field, "name"]), None)];
                if with_sibling {
                    graph["root"]["children"][0]
                        .as_object_mut()
                        .unwrap()
                        .remove("attempts");
                    expected.push((json!(["root", "children", 0, "attempts"]), Some("worker")));
                }
                graph_errors(&fixture, &graph, &expected);
                // Restoring common fields must not make an unknown variant acceptable.
                graph["root"]["children"][1][field]["name"] = json!("done");
                graph["root"]["children"][0]["attempts"] = json!(1);
                fixture.write("graph.json", &graph);
                let value = diagnostic(
                    &fixture
                        .run_command("finish", false)
                        .arg("--validate-only")
                        .env("ZEROSHOT_ERROR_FORMAT", "json")
                        .output()
                        .unwrap(),
                );
                assert_eq!(value["code"], "json.invalid");
                assert!(!value["message"].as_str().unwrap().contains("missing field"));
            }
        }
    }
    assert!(run_directories(&fixture).is_empty());
}

#[test]
fn definition_files_report_nested_siblings_and_runtime_fields_in_one_pass() {
    let fixture = Fixture::new();
    let mut graph = read(&fixture, "graph.json");
    let mut verifier = graph["root"]["children"][0].clone();
    verifier["kind"] = json!("verifier");
    verifier["name"] = json!("pause");
    verifier["signals"] = json!({});
    verifier.as_object_mut().unwrap().remove("attempts");
    let mut sibling = graph["root"]["children"][0].clone();
    sibling["name"] = json!("sibling");
    sibling.as_object_mut().unwrap().remove("worker");
    graph["root"]["children"] = json!([{
        "kind":"seq", "name":"nested", "state":{"kind":"null"},
        "promotedStatePaths":[], "children":[verifier, sibling]
    }]);
    fixture.write("graph.json", &graph);
    fixture.write(
        "runtime.json",
        &json!({"nodes":{
            "pause":{"kind":"agent", "lane":{}},
            "sibling":{"kind":"script"},
            "ask":{"kind":"request"}
        }}),
    );
    let mut command = fixture.run_command_with(
        "finish",
        false,
        &["--validate-only", "--target", "unregistered"],
    );
    command
        .env("ZEROSHOT_ERROR_FORMAT", "json")
        .env_remove("OPENAI_API_KEY");
    let value = diagnostic(&command.output().unwrap());
    assert_eq!(value["code"], "json.invalid");
    assert_eq!(value["details"]["truncated"], false);
    let expected = [
        (
            "graph",
            json!(["root", "children", 0, "children", 0, "attempts"]),
            Some("pause"),
        ),
        (
            "graph",
            json!(["root", "children", 0, "children", 0, "diagnostic"]),
            Some("pause"),
        ),
        (
            "graph",
            json!(["root", "children", 0, "children", 1, "worker"]),
            Some("sibling"),
        ),
        ("runtime config", json!(["harness"]), None),
        ("runtime config", json!(["provider"]), None),
        (
            "runtime config",
            json!(["nodes", "pause", "model"]),
            Some("pause"),
        ),
        (
            "runtime config",
            json!(["nodes", "pause", "lane", "harness"]),
            Some("pause"),
        ),
        (
            "runtime config",
            json!(["nodes", "pause", "lane", "provider"]),
            Some("pause"),
        ),
        (
            "runtime config",
            json!(["nodes", "sibling", "command"]),
            Some("sibling"),
        ),
    ]
    .into_iter()
    .map(|(kind, path, node)| (kind.to_owned(), path.to_string(), node.map(str::to_owned)))
    .collect();
    assert_eq!(paths(&value), expected, "{value}");
    let first = &value["details"]["errors"][0];
    assert_eq!(value["path"], first["path"]);
    assert_eq!(value["node"], first["node"]);
    for error in value["details"]["errors"].as_array().unwrap() {
        let file = if error["fileKind"] == "graph" {
            "graph.json"
        } else {
            "runtime.json"
        };
        assert_eq!(error["filePath"], json!(fixture.root.path(file)));
    }
    let text = fixture
        .run_command("finish", false)
        .arg("--validate-only")
        .output()
        .unwrap();
    let text = String::from_utf8(text.stderr).unwrap();
    for context in [
        "/root/children/0/children/0/attempts",
        "/root/children/0/children/0/diagnostic",
        "node pause",
        "/nodes/sibling/command",
        "runtime.json",
        "graph.json",
    ] {
        assert!(text.contains(context), "{text}");
    }
    graph["root"]["children"][0]["children"][1]
        .as_object_mut()
        .unwrap()
        .remove("name");
    fixture.write("graph.json", &graph);
    let unnamed = diagnostic(
        &fixture
            .run_command("finish", false)
            .arg("--validate-only")
            .env("ZEROSHOT_ERROR_FORMAT", "json")
            .output()
            .unwrap(),
    );
    for issue in unnamed["details"]["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|issue| issue["fileKind"] == "graph" && issue["path"][4] == 1)
    {
        assert!(
            issue["node"].is_null(),
            "unnamed child attributed to an ancestor: {issue}"
        );
    }
    assert!(run_directories(&fixture).is_empty());
}

#[test]
fn definition_files_cover_uniform_runtime_and_all_entry_points_before_target_access() {
    let fixture = Fixture::new();
    fixture.write("uniform.json", &json!({}));
    let graph = fixture.root.path("graph.json");
    let runtime = fixture.root.path("uniform.json");
    let input = fixture.root.path("input.json");
    for mut args in [
        vec![
            "run",
            "--title",
            "Definition diagnostics",
            "--graph",
            graph.to_str().unwrap(),
            "--uniform-runtime-config",
            runtime.to_str().unwrap(),
            "--input",
            input.to_str().unwrap(),
        ],
        vec![
            "profile",
            "set",
            "broken",
            "--graph",
            graph.to_str().unwrap(),
            "--uniform-runtime-config",
            runtime.to_str().unwrap(),
        ],
        vec![
            "resume",
            "0199f33f-3b44-7d21-9000-000000000001",
            "--uniform-runtime-config",
            runtime.to_str().unwrap(),
        ],
    ] {
        args.extend(["--target", "unregistered"]);
        let output = fixture
            .command(&args)
            .env("ZEROSHOT_ERROR_FORMAT", "json")
            .output()
            .unwrap();
        let value = diagnostic(&output);
        let expected = ["harness", "provider", "model"]
            .into_iter()
            .map(|field| {
                (
                    "uniform runtime config".to_owned(),
                    json!([field]).to_string(),
                    None,
                )
            })
            .collect();
        assert_eq!(paths(&value), expected, "{args:?}: {value}");
        assert_eq!(value["code"], "json.invalid");
    }
    assert!(run_directories(&fixture).is_empty());
    assert!(!fixture.root.path("config/run-profiles.json").exists());
}

#[test]
fn definition_files_preserve_typed_rejection_syntax_and_nesting_bounds() {
    let fixture = Fixture::new();
    let original = read(&fixture, "runtime.json");
    for (runtime, code) in [
        (
            json!({"harness":"codex","provider":"openai","nodes":{},"extra":"private-value"}),
            "json.unknown_field",
        ),
        (
            json!({"harness":"codex","provider":"openai","nodes":{"worker":{"kind":"agent","model":false}}}),
            "json.invalid",
        ),
        (
            json!({"harness":"codex","provider":"openai","nodes":{"worker":{"kind":"future"}}}),
            "json.invalid",
        ),
    ] {
        fixture.write("runtime.json", &runtime);
        let value = diagnostic(
            &fixture
                .run_command("finish", false)
                .arg("--validate-only")
                .env("ZEROSHOT_ERROR_FORMAT", "json")
                .output()
                .unwrap(),
        );
        assert_eq!(value["code"], code, "{value}");
        assert!(!value.to_string().contains("private-value"));
        assert!(!value.to_string().contains("missing field"), "{value}");
    }
    for text in [
        "{\n\"harness\":",
        "{} trailing",
        &format!("{}null{}", "[".repeat(513), "]".repeat(513)),
    ] {
        std::fs::write(fixture.root.path("runtime.json"), text).unwrap();
        let value = diagnostic(
            &fixture
                .run_command("finish", false)
                .arg("--validate-only")
                .env("ZEROSHOT_ERROR_FORMAT", "json")
                .output()
                .unwrap(),
        );
        assert_eq!(value["code"], "json.invalid");
        assert!(value["details"]["line"].as_u64().is_some());
        let message = value["message"].as_str().unwrap();
        assert!(
            message.contains("line") || message.contains("512"),
            "{value}"
        );
    }
    fixture.write("runtime.json", &original);
    success(
        &fixture
            .run_command("finish", false)
            .arg("--validate-only")
            .output()
            .unwrap(),
    );
    fixture.write(
        "uniform.json",
        &json!({"harness":"codex","provider":"openai","model":"provider-owned-model"}),
    );
    success(
        &fixture
            .command(&["run", "--title", "Definition control", "--graph"])
            .arg(fixture.root.path("graph.json"))
            .arg("--uniform-runtime-config")
            .arg(fixture.root.path("uniform.json"))
            .arg("--input")
            .arg(fixture.root.path("input.json"))
            .arg("--validate-only")
            .output()
            .unwrap(),
    );
    assert!(run_directories(&fixture).is_empty());
}

#[test]
fn definition_files_locate_typed_failures_inside_tagged_nodes() {
    let fixture = Fixture::new();
    let original = read(&fixture, "graph.json");
    for (field, invalid, reason, code) in [
        ("attempts", json!(0), "at least 1", "json.invalid"),
        ("attempts", json!(false), "integer", "json.invalid"),
        (
            "attemtps",
            json!("private-field-value"),
            "unknown field",
            "json.unknown_field",
        ),
    ] {
        let mut graph = original.clone();
        graph["root"]["children"][0]["name"] = json!("pause");
        graph["root"]["children"][0][field] = invalid;
        fixture.write("graph.json", &graph);
        let output = fixture
            .run_command("finish", false)
            .arg("--validate-only")
            .env("ZEROSHOT_ERROR_FORMAT", "json")
            .output()
            .unwrap();
        let value = diagnostic(&output);
        assert_eq!(value["code"], code);
        assert_eq!(value["path"], json!(["root", "children", 0, field]));
        assert_eq!(value["node"], "pause");
        let issue = &value["details"]["errors"][0];
        assert_eq!(issue["path"], value["path"]);
        assert_eq!(issue["node"], value["node"]);
        let message = value["message"].as_str().unwrap();
        assert!(
            message.contains(reason) && message.contains(field),
            "{value}"
        );
        assert!(!value.to_string().contains("private-field-value"));
        let human = fixture
            .run_command("finish", false)
            .arg("--validate-only")
            .output()
            .unwrap();
        let human = String::from_utf8(human.stderr).unwrap();
        for expected in ["/root/children/0", "node pause", reason, field] {
            assert!(human.contains(expected), "{human}");
        }
        assert!(!human.contains("private-field-value"));
    }
    assert!(run_directories(&fixture).is_empty());
}

#[test]
fn definition_files_do_not_reuse_unrelated_typed_error_positions() {
    let fixture = Fixture::new();
    let mut graph = read(&fixture, "graph.json");
    let mut second = graph["root"]["children"][0].clone();
    second["name"] = json!("second");
    second["attempts"] = json!(false);
    graph["root"]["children"][0]["attempts"] = json!(0);
    let children = graph["root"]["children"].as_array_mut().unwrap();
    let second_index = children.len();
    children.push(second);
    let runtime = json!({"harness":"codex","provider":"openai","nodes":{
        "first":{"kind":"agent","model":false},
        "second":{"kind":"agent","model":17}
    }});
    for (file, value) in [("graph.json", &graph), ("runtime.json", &runtime)] {
        std::fs::write(
            fixture.root.path(file),
            serde_json::to_vec_pretty(value).unwrap(),
        )
        .unwrap();
    }
    let invoke = |format| {
        fixture
            .run_command("finish", false)
            .arg("--validate-only")
            .env("ZEROSHOT_ERROR_FORMAT", format)
            .output()
            .unwrap()
    };
    let value = diagnostic(&invoke("json"));
    assert_eq!(value["code"], "json.invalid");
    let expected = [
        (
            "graph",
            json!(["root", "children", 0, "attempts"]),
            "worker",
        ),
        (
            "graph",
            json!(["root", "children", second_index, "attempts"]),
            "second",
        ),
        (
            "runtime config",
            json!(["nodes", "first", "model"]),
            "first",
        ),
        (
            "runtime config",
            json!(["nodes", "second", "model"]),
            "second",
        ),
    ]
    .into_iter()
    .map(|(kind, path, node)| (kind.into(), path.to_string(), Some(node.into())))
    .collect();
    assert_eq!(paths(&value), expected, "{value}");
    assert_eq!(value["details"]["line"], 0);
    assert_eq!(value["details"]["column"], 0);
    for issue in value["details"]["errors"].as_array().unwrap() {
        assert_eq!(issue["line"], 0, "{issue}");
        assert_eq!(issue["column"], 0, "{issue}");
    }
    assert!(!value["message"].as_str().unwrap().contains(" at line "));
    let output = invoke("text");
    assert_eq!(output.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&output.stderr).contains(" at line "));
    assert!(run_directories(&fixture).is_empty());
}

#[test]
fn definition_files_do_not_mix_reordered_fallback_paths_and_source_positions() {
    let fixture = Fixture::new();
    for (flag, invalid) in [
        ("--uniform-runtime-config", r#""model": """#),
        (
            "--runtime-config",
            r#""nodes": {"worker": {"kind": "agent", "model": ""}}"#,
        ),
    ] {
        for reverse in [false, true] {
            let mut fields = [invalid, r#""provider": "openai""#, r#""harness": """#];
            if reverse {
                fields.reverse();
            }
            std::fs::write(
                fixture.root.path("runtime.json"),
                format!("{{\n{}\n}}", fields.join(",\n")),
            )
            .unwrap();
            let invoke = |format| {
                fixture
                    .command(&["profile", "set", "broken", "--graph"])
                    .arg(fixture.root.path("graph.json"))
                    .arg(flag)
                    .arg(fixture.root.path("runtime.json"))
                    .env("ZEROSHOT_ERROR_FORMAT", format)
                    .output()
                    .unwrap()
            };
            let value = diagnostic(&invoke("json"));
            assert_eq!(value["code"], "json.invalid");
            assert_eq!(value["path"], json!(["harness"]));
            assert_eq!(value["details"]["line"], 0);
            assert_eq!(value["details"]["column"], 0);
            let issues = value["details"]["errors"].as_array().unwrap();
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0]["path"], value["path"]);
            assert_eq!(issues[0]["line"], 0);
            assert_eq!(issues[0]["column"], 0);
            assert!(!value["message"].as_str().unwrap().contains(" at line "));
            let human = invoke("text");
            assert_eq!(human.status.code(), Some(1));
            let text = String::from_utf8_lossy(&human.stderr);
            assert!(text.contains("/harness"));
            assert!(!text.contains(" at line "));
        }
    }
    assert!(run_directories(&fixture).is_empty());
}

#[test]
fn definition_files_report_syntax_without_earlier_rejected_values() {
    let fixture = Fixture::new();
    let sentinel = "SYNTHETIC_PRIVATE_SENTINEL";
    for (flag, runtime) in [
        (
            "--runtime-config",
            json!({"harness":"codex","provider":"openai","nodes":{
                "worker":{"kind":"agent","model":"provider-model","effort":sentinel}
            }}),
        ),
        (
            "--uniform-runtime-config",
            json!({"harness":"codex","provider":"openai","model":"provider-model","effort":sentinel}),
        ),
    ] {
        let valid_json = serde_json::to_string_pretty(&runtime).unwrap();
        for malformed in [false, true] {
            let text = if malformed {
                format!("{},\n}}", valid_json.trim_end_matches('}'))
            } else {
                valid_json.clone()
            };
            std::fs::write(fixture.root.path("runtime.json"), &text).unwrap();
            let invoke = |format| {
                let output = fixture
                    .command(&["profile", "set", "broken", "--graph"])
                    .arg(fixture.root.path("graph.json"))
                    .arg(flag)
                    .arg(fixture.root.path("runtime.json"))
                    .env("ZEROSHOT_ERROR_FORMAT", format)
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(1), "{output:?}");
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(!stderr.contains(sentinel), "rejected value was exposed");
                output
            };
            let value = diagnostic(&invoke("json"));
            assert_eq!(value["code"], "json.invalid");
            if malformed {
                let expected = serde_json::from_str::<Value>(&text).unwrap_err();
                assert!(
                    value["message"]
                        .as_str()
                        .unwrap()
                        .contains("trailing comma")
                );
                assert_eq!(value["details"]["line"], expected.line());
                assert_eq!(value["details"]["column"], expected.column());
            } else {
                let expected = if flag == "--runtime-config" {
                    json!(["nodes", "worker", "effort"])
                } else {
                    json!(["effort"])
                };
                assert_eq!(value["path"], expected);
                assert!(
                    value["message"]
                        .as_str()
                        .unwrap()
                        .contains("expected one of")
                );
            }
            let human = invoke("text");
            let stderr = String::from_utf8_lossy(&human.stderr);
            if malformed {
                assert!(stderr.contains("trailing comma") && stderr.contains("line"));
            }
        }
    }
    assert!(run_directories(&fixture).is_empty());
    assert!(!fixture.root.path("config/run-profiles.json").exists());
}

#[test]
fn definition_files_report_diagnostic_limits_explicitly() {
    let fixture = Fixture::new();
    let nodes: serde_json::Map<_, _> = (0..300)
        .map(|index| (format!("node_{index}"), json!({"kind":"agent"})))
        .collect();
    fixture.write(
        "runtime.json",
        &json!({"harness":"codex","provider":"openai","nodes":nodes}),
    );
    let value = diagnostic(
        &fixture
            .run_command("finish", false)
            .arg("--validate-only")
            .env("ZEROSHOT_ERROR_FORMAT", "json")
            .output()
            .unwrap(),
    );
    assert_eq!(value["details"]["truncated"], true);
    let count = value["details"]["errors"].as_array().unwrap().len();
    assert!((1..=256).contains(&count));
    assert!(value["message"].as_str().unwrap().contains("omitted"));
}
