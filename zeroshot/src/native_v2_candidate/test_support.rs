use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use openengine_cluster_protocol::{GraphSpec, RunId};
use openengine_cluster_protocol::{NodeInstructions, NodeName, WorkerRef};
use serde_json::{Value, json};

#[cfg(unix)]
use crate::native_v2_admission::NativeV2Admission;
use crate::native_v2_contract::{AdmittedRun, GIT_DELIVERY_MERGE_V2_WORKER_REF};
#[cfg(unix)]
use crate::native_v2_contract::RunSubmission;
use crate::native_v2_contract::{
    self, ExecutionId, ExecutionRef, NodeInstanceId, NodeInvocation, NodeRuntimeBinding,
};
use crate::native_v2_delivery::{DeliveryMode};
use crate::native_v2_delivery::contract::delivery_result_schema;
use crate::native_v2_runner::{NodeRunRequest, ResolvedEnvironment};

static NEXT_TEMPORARY_DIRECTORY: AtomicU64 = AtomicU64::new(1);

/// Minimal native agent fixture. Tests opt into extra grants and native settings explicitly.
pub(crate) fn test_agent(
    model: openengine_cluster_protocol::ModelId,
    effort: Option<openengine_cluster_protocol::ReasoningEffort>,
    session_scope: openengine_cluster_protocol::SessionScope,
    connections: openengine_cluster_protocol::DeclaredConnections,
) -> NodeRuntimeBinding {
    NodeRuntimeBinding::Agent {
        lane: None,
        model,
        effort,
        harness_config: None,
        context_window: None,
        max_tokens: None,
        session_scope,
        connections,
        mcp: Default::default(),
    }
}

pub(crate) struct TestDirectory(PathBuf);

impl TestDirectory {
    pub(crate) fn new(label: &str) -> Self {
        let serial = NEXT_TEMPORARY_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zeroshot-native-v2-{label}-{}-{serial}",
            std::process::id()
        ));
        #[cfg(windows)]
        crate::execution::platform::private_directory(&path)
            .assert_value_with("create private temporary test directory");
        #[cfg(not(windows))]
        fs::create_dir_all(&path).assert_value_with("create temporary test directory");
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn child(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    #[cfg(unix)]
    pub(crate) fn read(&self, name: &str) -> String {
        fs::read_to_string(self.child(name)).assert_value_with("read test file")
    }

    #[cfg(unix)]
    pub(crate) fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.child(name);
        fs::write(&path, contents).assert_value_with("write test file");
        path
    }

    #[cfg(unix)]
    pub(crate) fn write_executable(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.child(name);
        openengine_cluster_testkit::fixture::write_executable(&path, contents, 0o755)
            .assert_value_with("write test executable");
        path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn environment_name(value: &str) -> native_v2_contract::EnvironmentVariableName {
    native_v2_contract::EnvironmentVariableName::new(value)
        .assert_value_with("environment variable name")
}

#[cfg(unix)]
pub(crate) async fn admit(submission: RunSubmission) -> AdmittedRun {
    NativeV2Admission
        .admit(submission)
        .await
        .assert_value_with("admit test graph")
}

pub(crate) struct NodeRequestFixture<'a> {
    pub(crate) run_id: &'a str,
    pub(crate) node: &'a str,
    pub(crate) node_instance: u64,
    pub(crate) execution: u64,
    pub(crate) worker: &'a str,
    pub(crate) instructions: &'a str,
    pub(crate) input: Value,
    pub(crate) binding: NodeRuntimeBinding,
    pub(crate) environment: BTreeMap<native_v2_contract::EnvironmentVariableName, String>,
}

impl NodeRequestFixture<'_> {
    pub(crate) fn into_request(self) -> NodeRunRequest {
        let environment = ResolvedEnvironment::exact(&self.binding, self.environment)
            .assert_value_with("resolve test environment");
        NodeRunRequest {
            delivery_state: None,
            dispatch: Default::default(),
            invocation: NodeInvocation {
                reference: ExecutionRef {
                    origin_run_id: None,
                    public_run_id: None,
                    run_id: RunId::new(self.run_id),
                    node: NodeName::new(self.node).assert_value_with("node name"),
                    node_instance: NodeInstanceId::new(self.node_instance)
                        .assert_value_with("node instance"),
                    execution: ExecutionId::new(self.execution).assert_value_with("execution"),
                },
                worker: WorkerRef::new(self.worker).assert_value_with("worker reference"),
                instructions: Some(
                    NodeInstructions::new(self.instructions).assert_value_with("node instructions"),
                ),
                input: self.input,
                binding: self.binding,
            },
            environment,
        }
    }
}

use openengine_cluster_testkit::assertions::{AssertValue};

pub(crate) fn full_graph(children: Vec<Value>) -> GraphSpec {
    serde_json::from_value(json!({
        "profile":"openengine.graph.full/v1",
        "initialInput":{"kind":"null"},
        "policy":{"policy":"policy.native-v2@1","default":"deny"},
        "root":{
            "kind":"seq",
            "name":"root",
            "state":{"kind":"null"},
            "children":children,
            "promotedStatePaths":[]
        }
    }))
    .assert_value_with("test graph")
}

pub(crate) fn success_node_named(name: &str) -> Value {
    Value::Object(serde_json::Map::from_iter([
        ("kind".to_owned(), Value::String("succeed".to_owned())),
        ("name".to_owned(), Value::String(name.to_owned())),
        ("output".to_owned(), json!({"kind": "null"})),
        ("bindings".to_owned(), Value::Array(Vec::new())),
    ]))
}

pub(crate) fn success_node() -> Value {
    success_node_named("done")
}

pub(crate) fn git_delivery_node() -> Value {
    serde_json::json!({
        "kind":"verifier","name":"deliver","worker":GIT_DELIVERY_MERGE_V2_WORKER_REF,
        "input":{"kind":"null"},"output":delivery_result_schema(DeliveryMode::Merge)
            .assert_value_with("delivery result schema"),
        "inputBindings":[],"writeBindings":[],"timeoutMs":30000,"attempts":1,
        "signals":{"delivery":crate::native_v2_delivery::delivery_signal_labels(DeliveryMode::Merge)
            .assert_value_with("delivery signals")},
        "diagnostic":crate::native_v2_delivery::delivery_diagnostic_schema()
            .assert_value_with("delivery diagnostic schema")
    })
}

pub(crate) fn git(directory: &Path, arguments: &[&str]) {
    let status = Command::new("git")
        // Fixtures must not depend on the host Git installer's line-ending defaults.
        .args(["-c", "core.autocrlf=false"])
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .status()
        .assert_value_with("run git");
    assert!(status.success(), "git command failed: {arguments:?}");
}

pub(crate) fn git_output(directory: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "core.autocrlf=false"])
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .output()
        .assert_value_with("run git");
    assert!(output.status.success(), "git command failed: {arguments:?}");
    String::from_utf8(output.stdout)
        .assert_value_with("git output is UTF-8")
        .trim()
        .to_owned()
}

pub(crate) fn path_text(path: &Path) -> &str {
    path.to_str().assert_value_with("test path is UTF-8")
}

/// A GitHub App bot author, as a host would select it for delivered commits.
pub(crate) const BOT_AUTHOR: &str =
    "zeroshot-app[bot] <326899010+zeroshot-app[bot]@users.noreply.github.com>";

pub(crate) fn bot_commit_identity() -> openengine_cluster_protocol::CommitIdentity {
    openengine_cluster_protocol::CommitIdentity::new(
        "zeroshot-app[bot]",
        "326899010+zeroshot-app[bot]@users.noreply.github.com",
    )
    .assert_value()
}

/// The person who started a run, as a host would credit them on delivered commits.
pub(crate) const CO_AUTHOR: &str = "Ada Lovelace <ada@example.com>";

pub(crate) fn co_author_identity() -> openengine_cluster_protocol::CommitIdentity {
    openengine_cluster_protocol::CommitIdentity::new("Ada Lovelace", "ada@example.com")
        .assert_value()
}

/// Author and committer of one commit, as `name <email>|name <email>`.
pub(crate) fn commit_authorship(directory: &Path, revision: &str) -> String {
    git_output(
        directory,
        &["show", "-s", "--format=%an <%ae>|%cn <%ce>", revision],
    )
}

/// [`commit_authorship`] followed by the commit's full message on the next line.
pub(crate) fn commit_attribution(directory: &Path, revision: &str) -> String {
    git_output(
        directory,
        &["show", "-s", "--format=%an <%ae>|%cn <%ce>%n%B", revision],
    )
}

pub(crate) struct TestGitRepository {
    pub(crate) root: TestDirectory,
    pub(crate) remote: PathBuf,
    pub(crate) workspace: PathBuf,
    pub(crate) base: String,
}

impl TestGitRepository {
    pub(crate) fn candidate() -> Self {
        Self::new("candidate", "Candidate Test", "candidate@example.invalid")
    }

    pub(crate) fn delivery() -> Self {
        let repository = Self::new("delivery", "Test", "test@example.invalid");
        fs::write(repository.workspace.join("result.txt"), "delivered\n")
            .assert_value_with("write delivery result");
        repository
    }

    fn new(label: &str, user_name: &str, user_email: &str) -> Self {
        let root = TestDirectory::new(label);
        let remote = root.child("remote.git");
        let seed = root.child("seed");
        let workspace = root.child("workspace");
        git(root.path(), &["init", "--bare", path_text(&remote)]);
        git(root.path(), &["init", path_text(&seed)]);
        fs::write(seed.join("README.md"), "base\n").assert_value_with("write seed file");
        git(&seed, &["add", "README.md"]);
        git(
            &seed,
            &[
                "-c",
                &format!("user.name={user_name}"),
                "-c",
                &format!("user.email={user_email}"),
                "commit",
                "-m",
                "base",
            ],
        );
        git(&seed, &["branch", "-M", "main"]);
        git(&seed, &["remote", "add", "origin", path_text(&remote)]);
        git(&seed, &["push", "origin", "main"]);
        git(&remote, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        git(
            root.path(),
            &["clone", path_text(&remote), path_text(&workspace)],
        );
        let base = git_output(&workspace, &["rev-parse", "HEAD"]);
        Self {
            root,
            remote,
            workspace,
            base,
        }
    }
}

#[cfg(unix)]
pub(crate) fn local_delivery_authority(
    workspace: &Path,
    remote: &Path,
) -> crate::source_code_provider::adapters::core::GhCliDeliveryAuthority {
    use crate::source_code_provider::adapters::core::{GhCliAuthorityConfig, GhCliDeliveryAuthority};

    git(
        workspace,
        &[
            "config",
            "--local",
            "zeroshotTest.httpOrigin",
            path_text(remote),
        ],
    );
    let program = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/native_v2_delivery/tests/transport_fixture.sh");
    GhCliDeliveryAuthority::new(GhCliAuthorityConfig {
        git_identity: None,
        git_program: program.clone(),
        gh_program: program,
        home_directory: remote.parent().assert_value().to_owned(),
        api_deadline: std::time::Duration::from_secs(10),
        push_deadline: std::time::Duration::from_secs(10),
    })
}

#[cfg(unix)]
pub(crate) fn assert_removed_directories(paths: &[&str], expected_count: usize) {
    let unique = paths.iter().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(unique.len(), expected_count);
    for path in unique {
        assert!(
            !Path::new(path).exists(),
            "execution directory remains: {path}"
        );
    }
}

pub(crate) fn commit_all(workspace: &Path, message: &str) {
    git(workspace, &["add", "--all"]);
    git(
        workspace,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--no-verify",
            "--message",
            message,
        ],
    );
}

pub(crate) fn allocation_request<'a>(
    run_id: &'a RunId,
    admitted: &'a AdmittedRun,
    github_token: Option<&'a str>,
) -> crate::native_v2_platform::CapsuleAllocationRequest<'a> {
    crate::native_v2_platform::CapsuleAllocationRequest {
        git_credentials: None,
        commit_identity: None,
        commit_co_author: None,

        run_id,
        admitted,
        github_token,
        preparation: crate::native_v2_platform::CapsulePreparation::quiet(&admitted.runtime)
            .assert_value(),
    }
}

pub(crate) fn codex_runtime(
    size: openengine_cluster_protocol::RunSize,
    nodes: std::collections::BTreeMap<
        openengine_cluster_protocol::NodeName,
        crate::native_v2_contract::NodeRuntimeBinding,
    >,
) -> crate::native_v2_contract::RuntimePlan {
    crate::native_v2_contract::RuntimePlan::new(
        openengine_cluster_protocol::RuntimeLane::new(
            "codex",
            (openengine_cluster_protocol::CodexProvider::OpenAi).name(),
        )
        .assert_value(),
        size,
        nodes,
    )
}

/// Shell fragment used by process fixtures to record only the public execution labels.
#[cfg(unix)]
pub(crate) const CAPTURE_EXECUTION_ENVIRONMENT: &str = r#"
printf '%s\n' "$ZEROSHOT_RUN_ID" "$ZEROSHOT_NODE_NAME" "$ZEROSHOT_NODE_KIND" \
  "$ZEROSHOT_NODE_INSTANCE_ID" "$ZEROSHOT_EXECUTION_REF" \
  "$ZEROSHOT_NODE_ATTEMPT" "$ZEROSHOT_NODE_ITERATION" >> execution-context
"#;

#[cfg(unix)]
pub(crate) fn assert_execution_environment(
    actual: &str,
    reference: &ExecutionRef,
    dispatch: crate::native_v2_runner::NodeDispatchMetadata,
    kind: &str,
) {
    assert_eq!(
        actual,
        format!(
            "{}\n{}\n{kind}\n{}\n{}\n{}\n{}\n",
            reference.run_id.as_str(),
            reference.node.as_str(),
            reference.node_instance,
            reference.public_execution().assert_value().as_str(),
            dispatch.attempt,
            dispatch.iteration
        )
    );
}
