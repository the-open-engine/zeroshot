use super::*;
use crate::native_v2_candidate::test_support::{
    TestGitRepository, admit, full_graph, git, git_output, success_node,
};
use crate::native_v2_contract::{AdmittedRun, RunSubmission};
use crate::native_v2_delivery::{
    DeliveryMode, NativeV2DeliveryConfig, source_target, transport::source_credential,
    validation::TrustedDeliveryValidator,
};
use crate::native_v2_request::launch::{LaunchVisit, Reconciliation};
use crate::v2_run_ledger::{CreateRun, fake::FakeRunLedger};
use crate::native_v2_supervisor::RunEnvironment;
use crate::execution::driver::DriverCancellation;
use openengine_cluster_protocol::{ResolvedSource, RunId, TokenCount};
use openengine_cluster_testkit::fixture::write_executable;
use serde_json::{Value, json};
use std::fs;
use tokio::sync::watch;

struct Fixture {
    repo: TestGitRepository,
    parent: AdmittedRun,
    native: BTreeMap<String, String>,
}

impl Fixture {
    async fn new() -> Self {
        let repo = TestGitRepository::candidate();
        platform::ensure_private_directory(&repo.root.child("handoffs")).unwrap();
        let config = repo.root.write(
            "config",
            &format!(
                "[url \"{}\"]\n  insteadOf = https://github.com/example/project.git\n",
                repo.remote.display()
            ),
        );
        let native = BTreeMap::from([
            ("GIT_CONFIG_GLOBAL".into(), config.display().to_string()),
            ("HOME".into(), repo.root.path().display().to_string()),
            (
                "PATH".into(),
                format!("{}:/usr/bin:/bin", repo.root.path().display()),
            ),
        ]);
        let graph = full_graph(vec![
            json!({"kind":"step","name":"worker","worker":"worker.task@1","instructions":"Read files.","input":{"kind":"null"},"output":{"kind":"null"},"inputBindings":[],"writeBindings":[],"attempts":1}),
            success_node(),
        ]);
        let request:RunSubmission=serde_json::from_value(json!({
            "title":"Test hand-off","graph":graph,"initialInput":null,
            "runtime":{"harness":"codex","provider":"openai","size":"host","nodes":{"worker":{"kind":"agent","model":"worker"}},
                "globalAgents":{"handoffReconciliation":{"runtime":{"kind":"agent","model":"repair"},"instructions":"Preserve both changes."}}},
            "source":{"repository":"example/project","branch":"main","revision":repo.base},
            "submissionKey":"handoff-test"
        })).unwrap();
        let mut parent = admit(request).await;
        parent.public_run_id = Some(RunId::new("parent"));
        Self {
            repo,
            parent,
            native,
        }
    }

    async fn scope(&self, cancellation: watch::Receiver<bool>) -> Reconciliation {
        let scope = Reconciliation {
            run_id: RunId::new("current-attempt"),
            ledger: std::sync::Arc::new(FakeRunLedger::new()),
            cancellation,
        };
        scope
            .ledger
            .create_or_get(CreateRun {
                run_id: scope.run_id.clone(),
                submission_key: openengine_cluster_protocol::IdempotencyKey::new("test").unwrap(),
                submission_digest: openengine_cluster_protocol::Sha256Digest::new("0".repeat(64))
                    .unwrap(),
                admitted: self.parent.clone(),
            })
            .await
            .unwrap();
        scope
    }

    fn visit(&self, key: &str) -> LaunchVisit {
        serde_json::from_value(json!({
            "parentRunId":"parent","execution":key,"node":"handoff","kind":"handoff",
            "choice":{"profile":"child","environment":"test"},
            "launch":{"profile":"child","environment":"test","workspace":{"kind":"parent_checkout","returnChanges":true}},
            "input":null
        })).unwrap()
    }

    fn transfer(&self, key: &str) -> LocalTransfer<'_> {
        LocalTransfer::new(
            (&self.parent, &self.repo.workspace, &self.native),
            Path::new("/usr/bin/git"),
            &self.repo.root.child(&format!("state-{key}")),
        )
    }

    async fn prepare(&self, key: &str) -> ResolvedSource {
        self.transfer(key)
            .prepare(&self.visit(key), &self.repo.root.child(key))
            .await
            .unwrap()
    }

    async fn returned(
        &self,
        key: &str,
        source: &ResolvedSource,
        validator: Option<&TrustedDeliveryValidator>,
    ) -> Result<Value, String> {
        let storage = self.repo.root.child(&format!("grant-{key}"));
        platform::ensure_private_directory(&storage).unwrap();
        let grant = ReturnAuthority {
            source: source.clone(),
            storage,
            native: Some(self.native.clone()),
        };
        let config = NativeV2DeliveryConfig {
            delivery_run_id: RunId::new(key),
            adopt_existing_delivery: false,
            local_branch: Some(source.branch.to_string()),
            git_identity: None,
            commit_identity: None,
            commit_co_author: None,
            workspace: self.repo.root.child(key),
            git_program: "/usr/bin/git".into(),
            target: source_target(source, DeliveryMode::Push).unwrap(),
            poll: Default::default(),
        };
        let (_stop, cancel) = watch::channel(false);
        let receipt = grant
            .publish(delivery::Push {
                config: &config,
                credentials: source_credential("", None),
                validator,
                cancellation: DriverCancellation::new(cancel),
                title: "Return",
                description: "",
            })
            .await?;
        Ok(
            json!({"version":"v1","mode":"push","outcome":"pushed","repository":receipt.repository,
            "targetBranch":receipt.target_branch,"headBranch":receipt.head_branch,"headRevision":receipt.head_revision}),
        )
    }

    async fn apply(&self, keys: &[&str]) -> Result<(), String> {
        let (_stop, cancel) = watch::channel(false);
        let transfers = keys
            .iter()
            .map(|key| self.transfer(key))
            .collect::<Vec<_>>();
        reconcile(
            &transfers,
            &RunEnvironment::without_credentials(),
            &self.repo.root.child("handoffs"),
            self.scope(cancel).await,
        )
        .await
    }
}

#[tokio::test]
async fn snapshot_preserves_real_index_and_branch_and_does_not_execute_worker_config() {
    let fixture = Fixture::new().await;
    let repo = &fixture.repo;
    let parent = &repo.workspace;
    fs::write(parent.join("added"), "staged").unwrap();
    git(parent, &["add", "added"]);
    fs::write(parent.join("added"), "unstaged").unwrap();
    fs::write(parent.join(".gitattributes"), "*.test filter=denied\n").unwrap();
    git(
        parent,
        &["config", "filter.denied.clean", "touch UNTRUSTED; exit 1"],
    );
    git(parent, &["config", "filter.denied.required", "true"]);
    fs::write(parent.join("new.test"), "new").unwrap();
    fs::write(parent.join(".gitignore"), "hidden\nforced*\n").unwrap();
    fs::write(parent.join("forced file"), "staged").unwrap();
    git(parent, &["add", "-f", "forced file"]);
    fs::write(parent.join("forced file"), "latest").unwrap();
    fs::write(parent.join("hidden"), "ignored").unwrap();
    fs::remove_file(parent.join("README.md")).unwrap();
    let index = fs::read(parent.join(".git/index")).unwrap();
    let refs = git_output(parent, &["show-ref"]);
    let source = fixture.prepare("visit1").await;
    assert_eq!(repo.root.read("visit1/added"), "unstaged");
    assert_eq!(repo.root.read("visit1/forced file"), "latest");
    assert_eq!(repo.root.read("visit1/new.test"), "new");
    assert!(!repo.root.child("visit1/hidden").exists());
    assert!(!repo.root.child("visit1/README.md").exists());
    assert!(!parent.join("UNTRUSTED").exists());
    assert_eq!(index, fs::read(parent.join(".git/index")).unwrap());
    assert_eq!(refs, git_output(parent, &["show-ref"]));
    assert_eq!(git_output(&repo.remote, &["rev-parse", "main"]), repo.base);
    assert_eq!(
        git_output(&repo.remote, &["rev-parse", source.branch.as_str()]),
        source.revision.as_str()
    );
    let transfer = fixture.transfer("visit1");
    git(
        &repo.remote,
        &[
            "update-ref",
            &format!("refs/heads/{}", source.branch),
            &repo.base,
        ],
    );
    assert!(transfer.cleanup().await.unwrap_err().contains("preserved"));
    let pinned = transfer
        .prepare(&fixture.visit("visit1"), &repo.root.child("recovered"))
        .await
        .unwrap();
    assert_eq!(pinned, source);
    assert_eq!(repo.root.read("recovered/added"), "unstaged");
    assert_eq!(
        git_output(&repo.remote, &["rev-parse", source.branch.as_str()]),
        repo.base
    );
}

#[tokio::test]
async fn verified_batch_folds_clean_returns_then_replays_without_reapplying() {
    let fixture = Fixture::new().await;
    let repo = &fixture.repo;
    let first = fixture.prepare("first").await;
    let second = fixture.prepare("second").await;
    fs::write(repo.root.child("first/result"), [0, 255, 128]).unwrap();
    fs::rename(
        repo.root.child("second/README.md"),
        repo.root.child("second/moved"),
    )
    .unwrap();
    fs::write(repo.workspace.join("parent"), "local").unwrap();
    git(&repo.workspace, &["add", "parent"]);
    let index = fs::read(repo.workspace.join(".git/index")).unwrap();
    for (key, source) in [("first", &first), ("second", &second)] {
        let receipt = fixture.returned(key, source, None).await.unwrap();
        let transfer = fixture.transfer(key);
        let mut wrong = receipt.clone();
        wrong["headBranch"] = json!("other");
        assert!(transfer.verify_return(source, &wrong).await.is_err());
        transfer.verify_return(source, &receipt).await.unwrap();
        transfer.cleanup().await.unwrap();
        transfer.cleanup().await.unwrap();
    }
    fixture.apply(&["first", "second"]).await.unwrap();
    assert_eq!(
        fs::read(repo.workspace.join("result")).unwrap(),
        [0, 255, 128]
    );
    assert_eq!(repo.root.read("workspace/moved"), "base\n");
    assert!(!repo.workspace.join("README.md").exists());
    assert_eq!(repo.root.read("workspace/parent"), "local");
    assert_eq!(
        git_output(&repo.workspace, &["rev-parse", "HEAD"]),
        repo.base
    );
    assert_eq!(fs::read(repo.workspace.join(".git/index")).unwrap(), index);
    fs::write(repo.workspace.join("result"), "later").unwrap();
    let retained = hosted::AppliedReturns::capture(&repo.workspace)
        .unwrap()
        .unwrap();
    let checkpoint = serde_json::to_vec(&retained).unwrap();
    let storage = repo.root.child("handoffs");
    fs::rename(&storage, repo.root.child("old-run")).unwrap();
    assert!(
        hosted::AppliedReturns::capture(&repo.workspace)
            .unwrap()
            .is_none()
    );
    serde_json::from_slice::<hosted::AppliedReturns>(&checkpoint)
        .unwrap()
        .restore(&repo.workspace)
        .unwrap();
    let applied = reconciliation::applied(&storage).unwrap();
    assert!(applied.contains(&fixture.visit("first").execution));
    assert!(applied.contains(&fixture.visit("second").execution));
    assert!(!applied.contains(&fixture.visit("pending").execution));
    fixture.apply(&["first", "second"]).await.unwrap();
    assert_eq!(repo.root.read("workspace/result"), "later");
}

#[tokio::test]
async fn unchanged_return_requires_validation_and_exact_head() {
    let fixture = Fixture::new().await;
    let source = fixture.prepare("unchanged").await;
    let program = fixture.repo.root.child("validate");
    write_executable(&program,"#!/bin/sh\ncat >/dev/null\nprintf '%s' '{\"verdict\":\"refused\",\"reason\":\"reject\"}'\n",0o700).unwrap();
    let validator =
        TrustedDeliveryValidator::new(program.clone(), &fixture.repo.root.child("unchanged"))
            .unwrap();
    assert!(
        fixture
            .returned("unchanged", &source, Some(&validator))
            .await
            .is_err()
    );
    write_executable(
        &program,
        "#!/bin/sh\ncat >/dev/null\nprintf '%s' '{\"verdict\":\"accepted\"}'\n",
        0o700,
    )
    .unwrap();
    let receipt = fixture
        .returned("unchanged", &source, Some(&validator))
        .await
        .unwrap();
    assert_eq!(receipt["headRevision"], source.revision.as_str());
    let transfer = fixture.transfer("unchanged");
    transfer.verify_return(&source, &receipt).await.unwrap();
    fixture.apply(&["unchanged"]).await.unwrap();
    transfer.cleanup().await.unwrap();
    assert!(fixture.returned("unchanged", &source, None).await.is_err());
}

#[tokio::test]
async fn ignored_obstruction_blocks_entire_batch() {
    let fixture = Fixture::new().await;
    let source = fixture.prepare("obstructed").await;
    let repo = &fixture.repo;
    fs::write(repo.root.child("obstructed/added"), "new").unwrap();
    fs::write(repo.root.child("obstructed/blocked"), "new").unwrap();
    fs::write(repo.workspace.join(".gitignore"), "blocked\n").unwrap();
    fs::write(repo.workspace.join("blocked"), "private").unwrap();
    let receipt = fixture.returned("obstructed", &source, None).await.unwrap();
    fixture
        .transfer("obstructed")
        .verify_return(&source, &receipt)
        .await
        .unwrap();
    assert!(
        fixture
            .apply(&["obstructed"])
            .await
            .unwrap_err()
            .contains("obstruction")
    );
    assert_eq!(repo.root.read("workspace/blocked"), "private");
    assert!(!repo.workspace.join("added").exists());
}

#[tokio::test]
async fn same_branch_collision_is_never_adopted_or_deleted() {
    let fixture = Fixture::new().await;
    let visit = fixture.visit("collision");
    let name = format!("refs/heads/zeroshot/visit-{}", digest(&visit).unwrap());
    git(
        &fixture.repo.remote,
        &["update-ref", &name, &fixture.repo.base],
    );
    let transfer = fixture.transfer("collision");
    assert!(
        transfer
            .prepare(&visit, &fixture.repo.root.child("collision"))
            .await
            .is_err()
    );
    transfer.cleanup().await.unwrap();
    assert_eq!(
        git_output(&fixture.repo.remote, &["rev-parse", &name]),
        fixture.repo.base
    );
}

struct RepairAgent {
    workspace: std::path::PathBuf,
    touch_unrelated: bool,
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl crate::native_v2_runner::NodeRunner for RepairAgent {
    async fn start(
        &self,
        request: crate::native_v2_runner::NodeRunRequest,
    ) -> Result<crate::native_v2_runner::NodeHandle, crate::native_v2_runner::NodeRunnerError> {
        use crate::native_v2_contract::NodeCompletion;
        use crate::native_v2_runner::remote_node_handle;
        let call = self
            .calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let prompt = request.invocation.instructions.as_ref().unwrap().as_str();
        assert!(prompt.contains("Preserve both changes."));
        assert!(prompt.contains("README.md"));
        assert!(prompt.contains("other"));
        assert!(!self.workspace.join(".git").exists());
        let parent = if call == 0 { "ours" } else { "merge0" };
        for name in ["other", "README.md"] {
            let conflict = fs::read_to_string(self.workspace.join(name)).unwrap();
            assert!(conflict.contains(&format!("\n{parent}\n|||||||")));
            assert!(conflict.contains(&format!("\nbase\n=======\ntheirs{call}\n>>>>>>>")));
            fs::write(self.workspace.join(name), format!("merge{call}\n")).unwrap();
        }
        if self.touch_unrelated {
            fs::write(self.workspace.join("unrelated"), "unexpected").unwrap();
        }
        let reference = request.invocation.reference;
        let (handle, bridge) = remote_node_handle(reference.clone());
        use crate::native_v2_contract::TokenUsageDelta;
        bridge
            .record_token_usage(Some(TokenUsageDelta {
                input_tokens: TokenCount::new(7).unwrap(),
                output_tokens: TokenCount::new(3).unwrap(),
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
            }))
            .await?;
        bridge.finish(Ok(NodeCompletion {
            reference,
            outcome: openengine_cluster_protocol::WorkerOutcome::Verified {
                output: json!(true),
                artifacts: Vec::new(),
            },
        }));
        Ok(handle)
    }

    async fn close_run(&self, _run_id: &RunId) {}
}

async fn repair_fixture(touch_unrelated: bool) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let fixture = Fixture::new().await;
    let repo = &fixture.repo;
    fs::write(repo.workspace.join("other"), "base\n").unwrap();
    let mut transfers = vec![];
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let repair = move |plan: &AdmittedRun,
                       workspace: &Path|
          -> Result<Arc<dyn crate::native_v2_runner::NodeRunner>, String> {
        assert_eq!(plan.runtime.nodes().len(), 1);
        assert!(
            serde_json::to_string(&plan.runtime)
                .unwrap()
                .contains("repair")
        );
        Ok(Arc::new(RepairAgent {
            workspace: workspace.to_owned(),
            touch_unrelated,
            calls: observed.clone(),
        }))
    };
    for (call, key) in ["a", "b"].into_iter().enumerate() {
        let source = fixture.prepare(key).await;
        for name in ["README.md", "other"] {
            fs::write(repo.root.child(key).join(name), format!("theirs{call}\n")).unwrap();
        }
        let receipt = fixture.returned(key, &source, None).await.unwrap();
        let mut transfer = fixture.transfer(key);
        transfer.verify_return(&source, &receipt).await.unwrap();
        transfer.repair = Some(&repair);
        transfers.push(transfer);
    }
    for name in ["README.md", "other"] {
        fs::write(repo.workspace.join(name), "ours\n").unwrap();
    }
    let (_stop, cancel) = watch::channel(false);
    let scope = fixture.scope(cancel).await;
    let result = reconcile(
        &transfers,
        &RunEnvironment::without_credentials(),
        &repo.root.child("handoffs"),
        scope.clone(),
    )
    .await;
    if touch_unrelated {
        assert!(result.unwrap_err().contains("unrelated"));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(repo.root.read("workspace/README.md"), "ours\n");
        assert!(!repo.workspace.join("unrelated").exists());
    } else {
        result.unwrap();
        reconcile(
            &transfers,
            &RunEnvironment::without_credentials(),
            &repo.root.child("handoffs"),
            scope.clone(),
        )
        .await
        .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(repo.root.read("workspace/README.md"), "merge1\n");
        assert_eq!(repo.root.read("workspace/other"), "merge1\n");
    }
    let stored = scope.ledger.get(&scope.run_id).await.unwrap().unwrap();
    let usage = stored.snapshot.token_usage.unwrap();
    let expected = if touch_unrelated { 3 } else { 6 };
    assert_eq!(usage.output_tokens, TokenCount::new(expected).unwrap());
}

#[tokio::test]
async fn each_conflicting_return_uses_the_accumulated_parent_once() {
    repair_fixture(false).await;
}

#[tokio::test]
async fn unrelated_agent_edit_rejects_the_whole_batch() {
    repair_fixture(true).await;
}

use crate::native_v2_request::launch::{LaunchError, LaunchReply, RunLaunchController};
use hosted::{GitController, GitLaunchPort, GitLaunchRequest, GitLaunchState};
use std::sync::{Arc, Mutex};

struct Assignment {
    source: ResolvedSource,
    state: Mutex<GitLaunchState>,
}

#[async_trait::async_trait]
impl GitLaunchPort for Assignment {
    async fn exchange(&self, request: &GitLaunchRequest) -> Result<GitLaunchState, LaunchError> {
        let mut state = self.state.lock().unwrap();
        if let GitLaunchRequest::Visit {
            visit,
            revision: Some(revision),
        } = request
        {
            assert!(state.source.is_none());
            state.source = Some(ResolvedSource {
                revision: revision.clone(),
                branch: hosted::visit_branch(visit).unwrap(),
                ..self.source.clone()
            });
        }
        Ok(state.clone())
    }
}

#[async_trait::async_trait]
impl RunLaunchController for Assignment {
    async fn sync(&self, _visit: &LaunchVisit) -> Result<LaunchReply, LaunchError> {
        let mut state = self.state.lock().unwrap();
        let run_id = RunId::new("child");
        assert!(state.source.is_some());
        state.accepted = true;
        Ok(if state.receipt.is_some() {
            LaunchReply::Succeeded {
                run_id,
                output: Value::Null,
            }
        } else {
            LaunchReply::Accepted { run_id }
        })
    }

    async fn abandon(&self, _visit: &LaunchVisit) -> Result<(), LaunchError> {
        unreachable!()
    }
}

#[tokio::test]
async fn registered_parent_keeps_its_offline_snapshot_and_applies_a_verified_return_once() {
    let f = Fixture::new().await;
    let repo = &f.repo;
    let visit = f.visit("visit");
    let assignment = Arc::new(Assignment {
        source: f.parent.source.clone().unwrap(),
        state: Mutex::new(GitLaunchState::default()),
    });
    let controller = || GitController {
        inner: assignment.clone(),
        port: assignment.clone(),
        validator: None,
        containment: None,
        admitted: f.parent.clone(),
        environment: RunEnvironment::without_credentials(),
        workspace: repo.workspace.clone(),
        storage: repo.root.child("handoffs"),
        git: "/usr/bin/git".into(),
        network: f.native.clone(),
        token: None,
        credentials: None,
    };
    fs::write(repo.workspace.join("dirty"), "before").unwrap();
    assert!(matches!(
        controller().sync(&visit).await.unwrap(),
        LaunchReply::Accepted { .. }
    ));
    let snapshot = assignment.state.lock().unwrap().source.clone().unwrap();
    fs::write(repo.workspace.join("dirty"), "later").unwrap();
    let successor = controller();
    assert!(matches!(
        successor.sync(&visit).await.unwrap(),
        LaunchReply::Accepted { .. }
    ));
    git(
        repo.root.path(),
        &[
            "clone",
            "--branch",
            snapshot.branch.as_str(),
            "remote.git",
            "child",
        ],
    );
    assert_eq!(repo.root.read("child/dirty"), "before");
    fs::write(repo.root.child("child/result"), "returned").unwrap();
    let receipt = f.returned("child", &snapshot, None).await.unwrap();
    let mut wrong = receipt.clone();
    wrong["headRevision"] = json!(snapshot.revision);
    assignment.state.lock().unwrap().receipt = Some(wrong);
    assert_eq!(
        successor.sync(&visit).await.unwrap_err(),
        LaunchError::Unsupported
    );
    assert!(!repo.workspace.join("result").exists());
    assignment.state.lock().unwrap().receipt = Some(receipt);
    assert!(matches!(
        successor.sync(&visit).await.unwrap(),
        LaunchReply::Succeeded { .. }
    ));
    let (_stop, cancel) = watch::channel(false);
    successor
        .reconcile(std::slice::from_ref(&visit), f.scope(cancel.clone()).await)
        .await
        .unwrap();
    assert_eq!(repo.root.read("workspace/result"), "returned");
    assert_eq!(repo.root.read("workspace/dirty"), "later");
    fs::write(repo.workspace.join("result"), "after").unwrap();
    controller()
        .reconcile(&[visit], f.scope(cancel).await)
        .await
        .unwrap();
    assert_eq!(repo.root.read("workspace/result"), "after");
}
