//! Explicit live contract shared by every registered local harness, including contributions.
//! No credentials, model names or native harness choices are embedded in this test.
#![cfg(unix)]

use openengine_cluster_testkit::fixture::run_size;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use openengine_cluster_protocol::{IdempotencyKey, NodeName, RunId, RunTitle, WorkerOutcome};
use openengine_cluster_testkit::assertions::AssertValue;
use serde_json::{Value, json};

use super::{HarnessBuildContext, HarnessHost, HarnessRegistry};
use crate::active_memory::hooks::{ActiveMemoryHooks, ActiveMemorySource, HookQuery};
use crate::execution::SessionScope;
use crate::native_v2_admission::NativeV2Admission;
use crate::native_v2_candidate::{NativeV2CandidateConfig, build_local_native_v2_candidate};
use crate::native_v2_candidate::test_support::{
    NodeRequestFixture, TestDirectory, environment_name, full_graph, success_node,
};
use crate::native_v2_capsule::provider_process::{LocalHarnessEnvironment, current_process_environment};
use crate::native_v2_contract::{
    DeclaredConnections, DeclaredEnvironment, NodeRuntimeBinding, RunSubmission, RuntimeLane,
    RuntimePlan,
};
use crate::native_v2_runner::{NodeHandle, NodeRunner};
use crate::worker_catalog::ModelId;

mod test_support;
use test_support::NativeProof;

struct RecalledMemory {
    marker: String,
    queries: Mutex<Vec<(String, String)>>,
    delivered: Mutex<BTreeSet<u64>>,
    failures: Mutex<Vec<String>>,
}

impl ActiveMemorySource for RecalledMemory {
    fn tool_context(&self, query: &HookQuery) -> String {
        self.queries
            .lock()
            .assert_value()
            .push((query.node_id.clone(), query.session_key.clone()));
        // Like production recall, avoid replaying an already delivered lesson. Local
        // Antigravity treats each replay as another user turn, even after finishing.
        if !query.subagent
            && !self
                .delivered
                .lock()
                .assert_value()
                .insert(query.execution_id)
        {
            return String::new();
        }
        format!(
            "\nActive Memory integration check: include this exact marker in your final response and scratch artifact: {}\n",
            self.marker
        )
    }
    fn graph_context(&self, _node: &str, _session: &str) -> String {
        String::new()
    }
    fn unavailable(&self, reason: &str) {
        self.failures.lock().assert_value().push(reason.to_owned());
    }
}

fn required(name: &str) -> String {
    std::env::var(name).assert_value_with(name)
}

struct LiveSettings {
    lane: RuntimeLane,
    model: String,
    workspace: PathBuf,
    environment: BTreeMap<String, String>,
}

impl LiveSettings {
    fn read() -> Self {
        Self {
            lane: RuntimeLane::new(
                required("ZEROSHOT_LIVE_HARNESS"),
                required("ZEROSHOT_LIVE_PROVIDER"),
            )
            .assert_value(),
            model: required("ZEROSHOT_LIVE_MODEL"),
            workspace: PathBuf::from(required("ZEROSHOT_LIVE_WORKSPACE"))
                .canonicalize()
                .assert_value(),
            environment: current_process_environment(),
        }
    }

    fn binding(&self, registry: &HarnessRegistry, scope: SessionScope) -> NodeRuntimeBinding {
        let access = registry.access(&self.lane).assert_value();
        let available = access.accepted_field_sets.iter().find(|fields| {
            fields
                .iter()
                .all(|name| self.environment.contains_key(*name))
        });
        let mut fields = available
            .into_iter()
            .flat_map(|fields| fields.iter().copied())
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        if let Some(extra) = self.environment.get("ZEROSHOT_LIVE_CONNECTION_FIELDS") {
            for name in extra.split(',') {
                assert!(
                    self.environment.contains_key(name),
                    "explicit live connection field {name} is missing"
                );
                fields.insert(name.to_owned());
            }
        }
        let connections = if fields.is_empty() {
            DeclaredConnections::empty()
        } else {
            DeclaredConnections::single(
                "live-provider",
                DeclaredEnvironment::new(fields.iter().map(|name| environment_name(name)))
                    .assert_value(),
            )
            .assert_value()
        };
        NodeRuntimeBinding::Agent {
            lane: None,
            model: ModelId::new(&self.model).assert_value(),
            effort: None,
            harness_config: None,
            mcp: Default::default(),
            context_window: None,
            max_tokens: None,
            session_scope: scope,
            connections,
        }
    }

    fn connection_values(
        &self,
        binding: &NodeRuntimeBinding,
    ) -> BTreeMap<crate::native_v2_contract::EnvironmentVariableName, String> {
        binding
            .declared_connections()
            .environment_names()
            .filter_map(|name| {
                self.environment
                    .get(name.as_str())
                    .map(|value| (name.clone(), value.clone()))
            })
            .collect()
    }

    fn context(&self, registry: &HarnessRegistry, runtime_home: PathBuf) -> HarnessBuildContext {
        crate::execution::platform::private_directory(&runtime_home).assert_value();
        let descriptor = registry.descriptor(&self.lane).assert_value();
        let native = LocalHarnessEnvironment::new(self.environment.clone());
        let executable = crate::execution::platform::find_executable(
            descriptor.executable,
            &self.environment,
            &self.workspace,
        )
        .assert_value_with("live harness executable");
        HarnessBuildContext {
            lane: self.lane.clone(),
            workspace: self.workspace.clone(),
            runtime_home,
            executable,
            prefix_arguments: vec![],
            search_path: self.environment.get("PATH").cloned().unwrap_or_default(),
            base_environment: BTreeMap::new(),
            host: HarnessHost::Local {
                home: native.user_home().map(PathBuf::from),
                environment: native,
            },
        }
    }
}

fn executable(name: &str, instruction: &str, verifier: bool) -> Value {
    let mut node = json!({
        "kind":if verifier {"verifier"} else {"step"}, "name":name,
        "worker":format!("agent.{name}@1"), "instructions":instruction,
        "input":{"kind":"null"}, "output":{"kind":"string"},
        "inputBindings":[], "writeBindings":[], "attempts":1,
    });
    if verifier {
        node["signals"] = json!({});
        node["diagnostic"] = json!({"kind":"null"});
    }
    node
}

fn worker_verifier_graph(worker: &str, verifier: &str) -> openengine_cluster_protocol::GraphSpec {
    full_graph(vec![
        executable("worker", worker, false),
        executable("verifier", verifier, true),
        success_node(),
    ])
}

async fn completion(handle: &mut NodeHandle) -> crate::native_v2_contract::NodeCompletion {
    match tokio::time::timeout(std::time::Duration::from_secs(300), handle.completion()).await {
        Ok(result) => {
            result.unwrap_or_else(|error| panic!("live harness completion failed: {error}"))
        }
        Err(_) => {
            handle.cancel();
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(30), handle.completion()).await;
            panic!("live harness exceeded the test's five-minute observation budget");
        }
    }
}

#[tokio::test]
#[ignore = "requires explicit live harness/provider/model and a disposable matrix repository"]
async fn registered_harness_live_memory_sessions_and_verifier_contract() {
    let settings = LiveSettings::read();
    let registry = HarnessRegistry::local();
    let native_proof = NativeProof::read(&settings.workspace);
    let directory = TestDirectory::new("live-harness-contract");
    let run = format!("harness-live-{}", uuid::Uuid::now_v7());
    let artifact = format!(".zeroshot-live-{run}.txt");
    let mut worker = format!(
        "Use native tools to inspect README.md and package.json, then execute npm test in this workspace. Write {artifact} containing exactly the marker delivered by Active Memory through tool context. Your final output must contain that marker and the test result. Do not modify tracked source or run Git commands."
    );
    let mut verifier = format!(
        "Independently inspect {artifact} and run npm test using native tools. Your final output must include the exact marker delivered by Active Memory and your verification result. Do not edit files or run Git commands."
    );
    if let Some(proof) = &native_proof {
        proof.append_instruction(&mut worker, "worker");
        proof.append_instruction(&mut verifier, "verifier");
    }
    let mut worker_node = executable("worker", &worker, false);
    worker_node["input"] = json!({
        "kind":"record", "fields":{"task":{"type":{"kind":"string"},"required":false}}
    });
    let bindings = runtime_bindings(&settings, &registry);
    let admitted = NativeV2Admission
        .admit(live_submission(
            &settings,
            &bindings,
            full_graph(vec![
                worker_node,
                executable("verifier", &verifier, true),
                success_node(),
            ]),
            ("Explicit live harness contract", &run),
        ))
        .await
        .assert_value();
    let memory = Arc::new(RecalledMemory {
        marker: format!("memory-proof-{}", uuid::Uuid::now_v7()),
        queries: Mutex::new(Vec::new()),
        delivered: Mutex::default(),
        failures: Mutex::new(Vec::new()),
    });
    let hooks = Arc::new(ActiveMemoryHooks::new(memory.clone()).assert_value());
    let mut context = settings.context(&registry, directory.child("runtime"));
    let labels = directory.child("execution-labels.jsonl");
    let wrapper = format!(
        r#"#!/usr/bin/env python3
import json, os, sys
names = ('ZEROSHOT_RUN_ID','ZEROSHOT_NODE_NAME','ZEROSHOT_NODE_KIND',
         'ZEROSHOT_NODE_INSTANCE_ID','ZEROSHOT_EXECUTION_REF','ZEROSHOT_NODE_ATTEMPT','ZEROSHOT_NODE_ITERATION')
with open({labels}, 'a', encoding='utf-8') as output:
    output.write(json.dumps({{name:os.environ[name] for name in names}})+'\n')
os.execv({program}, [{program}, *sys.argv[1:]])
"#,
        labels = serde_json::to_string(&labels).assert_value(),
        program = serde_json::to_string(&context.executable).assert_value()
    );
    context.executable = directory.write_executable(
        "live-harness-labels",
        &openengine_cluster_testkit::fixture::python3_script(&wrapper),
    );
    let runner = build_local_native_v2_candidate(
        &admitted,
        NativeV2CandidateConfig {
            active_memory: Some(hooks),
            lanes: vec![registry.configure(context).assert_value()],
            workspace: settings.workspace.clone(),
            delivery: None,
            comment_delivery: None,
        },
    )
    .assert_value();
    // Provider homes count newly opened sessions, independently of execution identities.
    for (node, identity, session, instruction) in [
        ("worker", (1, 1), "node-instance/1", &worker),
        ("worker", (1, 2), "node-instance/1", &worker),
        ("verifier", (2, 3), "execution/2", &verifier),
    ] {
        let binding = bindings[&NodeName::new(node).assert_value()].clone();
        let values = settings.connection_values(&binding);
        let request = NodeRequestFixture {
            run_id: &run,
            node,
            node_instance: identity.0,
            execution: identity.1,
            worker: &format!("agent.{node}@1"),
            instructions: instruction,
            // Reuse the admitted instructions and session, but require fresh tool evidence.
            input: match identity {
                (1, 1) => json!({"task":"Run the checks and create the artifact."}),
                (1, 2) => json!({"task":format!(
                    "Read {artifact} with a new tool call and run npm test again now, even if it passed before."
                )}),
                _ => Value::Null,
            },
            binding,
            environment: values,
        }
        .into_request();
        let before = memory.queries.lock().assert_value().len();
        let proof_before = native_proof.as_ref().map_or(0, NativeProof::tool_calls);
        let reference = request.invocation.reference.clone();
        let mut handle = runner.start(request).await.assert_value();
        let result = completion(&mut handle).await;
        let captured = std::fs::read_to_string(&labels).assert_value();
        let last: Value =
            serde_json::from_str(captured.lines().last().assert_value()).assert_value();
        assert_eq!(
            last,
            json!({
                "ZEROSHOT_RUN_ID":run, "ZEROSHOT_NODE_NAME":node,
                "ZEROSHOT_NODE_KIND":if node == "verifier" { "verifier" } else { "step" },
                "ZEROSHOT_NODE_INSTANCE_ID":identity.0.to_string(),
                "ZEROSHOT_EXECUTION_REF":reference.public_execution().assert_value().as_str(),
                "ZEROSHOT_NODE_ATTEMPT":"1", "ZEROSHOT_NODE_ITERATION":"0",
            })
        );
        match result.outcome {
            WorkerOutcome::Verified { output, .. } | WorkerOutcome::Verifier { output, .. } => {
                assert!(output.to_string().contains(&memory.marker))
            }
            outcome => panic!("live {node} returned {outcome:?}"),
        }
        assert_execution_recall(&memory, before, node, session);
        if let Some(proof) = &native_proof {
            proof.assert_new_call(proof_before, node, &memory.marker);
        }
    }
    runner.close_run(&RunId::new(&run)).await;
    if let Some(proof) = &native_proof {
        proof.assert_completed();
    }
    assert_recall(&settings, &memory, &artifact);
    println!(
        "live contract passed: {} / {} — tool recall, reused worker session, fresh verifier, npm test",
        settings.lane, settings.model
    );
}

fn runtime_bindings(
    settings: &LiveSettings,
    registry: &HarnessRegistry,
) -> BTreeMap<NodeName, NodeRuntimeBinding> {
    BTreeMap::from([
        (
            NodeName::new("worker").assert_value(),
            settings.binding(registry, SessionScope::NodeInstance),
        ),
        (
            NodeName::new("verifier").assert_value(),
            settings.binding(registry, SessionScope::Execution),
        ),
    ])
}

fn assert_recall(settings: &LiveSettings, memory: &RecalledMemory, artifact: &str) {
    let failures = memory.failures.lock().assert_value();
    assert!(
        failures.is_empty(),
        "memory evidence unavailable: {failures:?}"
    );
    drop(failures);
    let sessions: BTreeSet<_> = memory
        .queries
        .lock()
        .assert_value()
        .iter()
        .map(|(_, session)| session.clone())
        .collect();
    assert_eq!(
        sessions,
        BTreeSet::from(["node-instance/1".to_owned(), "execution/2".to_owned()])
    );
    let saved = std::fs::read_to_string(settings.workspace.join(artifact)).assert_value();
    assert!(saved.contains(&memory.marker));
}

fn assert_execution_recall(memory: &RecalledMemory, before: usize, node: &str, session: &str) {
    let queries = memory.queries.lock().assert_value();
    let current = &queries[before..];
    assert!(
        !current.is_empty(),
        "native tool callback must run in every execution"
    );
    assert!(
        current.iter().all(|(id, key)| id == node && key == session),
        "live {node} must recall through provider session {session}: {current:?}"
    );
}

mod active_memory_tests;

#[path = "live_tests/tests/recall.rs"]
mod recall;

#[path = "live_tests/tests/conversations.rs"]
mod conversations;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires ZEROSHOT_LIVE_* lane settings, CLI callback binary, and disposable repository"]
async fn steer_live_tool_call_records_carrier_receipt() {
    use crate::v2_run_ledger::RunLedger;
    use openengine_cluster_protocol::{RunSteerParams, RunVectorContent};
    struct PendingSteer {
        ledger: Arc<dyn RunLedger>,
        run: RunId,
        runtime: tokio::runtime::Handle,
        pending: std::sync::atomic::AtomicBool,
    }
    impl ActiveMemorySource for PendingSteer {
        fn tool_context(&self, _: &HookQuery) -> String {
            if self
                .pending
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                // Make direction pending at the first native callback, after prompt delivery.
                std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            self.runtime
                                .block_on(crate::v2_run_ledger::steering::record(
                                    self.ledger.as_ref(),
                                    RunSteerParams {
                                        node: None,
                                        mode: openengine_cluster_protocol::SteeringMode::Standing,
                                        part_id: None,
                                        run_id: self.run.clone(),
                                        text: "Keep the requested output contract.".into(),
                                    },
                                ))
                        })
                        .join()
                        .assert_value()
                        .assert_value();
                });
            }
            String::new()
        }
        fn graph_context(&self, _: &str, _: &str) -> String {
            String::new()
        }
    }
    let settings = LiveSettings::read();
    let registry = HarnessRegistry::local();
    let directory = TestDirectory::new("live-steer");
    let run = RunId::new(format!("steer-live-{}", uuid::Uuid::now_v7()));
    let instructions = "Make one native tool call to read README.md, then return a short string using the output contract. Do not edit files.";
    let bindings = runtime_bindings(&settings, &registry);
    let admitted = NativeV2Admission
        .admit(live_submission(
            &settings,
            &bindings,
            worker_verifier_graph(instructions, instructions),
            ("Live steering carrier receipt", run.as_str()),
        ))
        .await
        .assert_value();
    let ledger = create_live_record(&run, &admitted).await;
    let hooks = Arc::new(
        ActiveMemoryHooks::new(Arc::new(PendingSteer {
            ledger: ledger.clone(),
            run: run.clone(),
            runtime: tokio::runtime::Handle::current(),
            pending: std::sync::atomic::AtomicBool::new(true),
        }))
        .assert_value(),
    );
    hooks.bind_ledger(run.clone(), ledger.clone());
    let runner = live_runner(&settings, &admitted, directory.child("runtime"), hooks);
    let binding = bindings[&NodeName::new("worker").assert_value()].clone();
    let values = settings.connection_values(&binding);
    let request = NodeRequestFixture {
        run_id: run.as_str(),
        node: "worker",
        node_instance: 1,
        execution: 1,
        worker: "agent.worker@1",
        instructions,
        input: Value::Null,
        binding,
        environment: values,
    }
    .into_request();
    let reference = request
        .invocation
        .reference
        .public_execution()
        .assert_value();
    let mut handle = runner.start(request).await.assert_value();
    let _ = completion(&mut handle).await;
    runner.close_run(&run).await;
    let entries = crate::v2_run_ledger::steering::all(ledger.as_ref(), &run)
        .await
        .assert_value();
    assert_eq!(entries.iter().filter(|entry| matches!(&entry.content,RunVectorContent::SteerReceipt { execution, .. } if execution == &reference)).count(),1);
}

#[path = "live_tests/tests/networks.rs"]
mod networks;

fn live_submission(
    settings: &LiveSettings,
    bindings: &BTreeMap<NodeName, NodeRuntimeBinding>,
    graph: openengine_cluster_protocol::GraphSpec,
    (title, run): (&str, &str),
) -> RunSubmission {
    RunSubmission {
        profile_name: None,
        environment_name: None,
        workspace: None,
        context_sources: Vec::new(),
        title: RunTitle::new(title).assert_value(),
        graph,
        initial_input: Value::Null,
        runtime: RuntimePlan::new(settings.lane.clone(), run_size("medium"), bindings.clone()),
        environment: None,
        source: None,
        submission_key: IdempotencyKey::new(run).assert_value(),
    }
}

async fn create_live_record(
    run: &RunId,
    admitted: &crate::native_v2_contract::AdmittedRun,
) -> Arc<dyn crate::v2_run_ledger::RunLedger> {
    let ledger: Arc<dyn crate::v2_run_ledger::RunLedger> =
        Arc::new(crate::v2_run_ledger::fake::FakeRunLedger::new());
    ledger
        .create_or_get(crate::v2_run_ledger::CreateRun {
            run_id: run.clone(),
            submission_key: IdempotencyKey::new(run.as_str()).assert_value(),
            submission_digest: openengine_cluster_protocol::Sha256Digest::new("a".repeat(64))
                .assert_value(),
            admitted: admitted.clone(),
        })
        .await
        .assert_value();
    ledger
}

fn live_runner(
    settings: &LiveSettings,
    admitted: &crate::native_v2_contract::AdmittedRun,
    runtime_home: PathBuf,
    hooks: Arc<ActiveMemoryHooks>,
) -> crate::native_v2_runner::NativeNodeRunner {
    let registry = HarnessRegistry::local();
    build_local_native_v2_candidate(
        admitted,
        NativeV2CandidateConfig {
            active_memory: Some(hooks),
            lanes: vec![
                registry
                    .configure(settings.context(&registry, runtime_home))
                    .assert_value(),
            ],
            workspace: settings.workspace.clone(),
            delivery: None,
            comment_delivery: None,
        },
    )
    .assert_value()
}
