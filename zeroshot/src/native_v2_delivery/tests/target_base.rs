use super::*;
use crate::native_v2_candidate::test_support::{commit_all, path_text};
use std::process::Command;

const WORKFLOW: &str = ".github/workflows/ci.yml";

struct UpdatedTarget {
    repo: TempRepo,
    upstream: PathBuf,
    revision: String,
}

impl UpdatedTarget {
    fn new() -> Self {
        let mut repo = TempRepo::candidate();
        fs::create_dir_all(repo.workspace.join(".github/workflows")).assert_value();
        fs::write(repo.workspace.join(WORKFLOW), "name: original CI\n").assert_value();
        commit_all(&repo.workspace, "original workflow");
        git(&repo.workspace, &["push", "origin", "main"]);
        repo.base = git_output(&repo.workspace, &["rev-parse", "HEAD"]);
        fs::write(repo.workspace.join("result.txt"), "worker feature\n").assert_value();
        let upstream = repo.root.child("upstream");
        git(
            repo.root.path(),
            &["clone", path_text(&repo.remote), path_text(&upstream)],
        );
        let mut fixture = Self {
            repo,
            upstream,
            revision: String::new(),
        };
        fixture.advance("name: updated upstream CI\n");
        fixture
    }

    fn advance(&mut self, workflow: &str) {
        fs::write(self.upstream.join(WORKFLOW), workflow).assert_value();
        commit_all(&self.upstream, "update upstream CI");
        git(&self.upstream, &["push", "origin", "main"]);
        self.revision = git_output(&self.upstream, &["rev-parse", "HEAD"]);
    }

    fn harness(script: Script) -> (Self, Arc<FakeGitHub>, Arc<NativeV2DeliveryAdapter>) {
        let fixture = Self::new();
        let authority = Arc::new(FakeGitHub::new(fixture.repo.remote.clone(), script));
        let adapter = retained_adapter(
            &fixture.repo,
            authority.clone(),
            DeliveryPollPolicy::new(3, Duration::ZERO).assert_value(),
            DeliveryLineage::original("updated-target-before-push"),
        );
        (fixture, authority, adapter)
    }

    fn request(&self, mode: DeliveryMode) -> DeliveryRunRequest<'_> {
        DeliveryRunRequest {
            repo: &self.repo,
            attempts: 3,
            mode,
            run_id: "updated-target-before-push",
            refresh: None,
        }
    }

    fn head(&self) -> String {
        git_output(&self.repo.workspace, &["rev-parse", "HEAD"])
    }

    fn assert_review_baseline(&self, outcome: &WorkerOutcome) {
        let diagnostic = outcome_diagnostic(outcome);
        assert!(
            diagnostic.contains(&format!("sourceRevision: {}", self.repo.base)),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains(&format!("reviewBaseRevision: {}", self.repo.base)),
            "{diagnostic}"
        );
    }

    fn assert_unchanged_candidate(&self, head: &str) {
        assert_eq!(self.head(), head);
        assert_eq!(
            git_output(&self.repo.workspace, &["rev-parse", "HEAD^"]),
            self.repo.base
        );
        assert_eq!(
            fs::read_to_string(self.repo.workspace.join(WORKFLOW)).assert_value(),
            "name: original CI\n"
        );
        assert_eq!(
            fs::read_to_string(self.repo.workspace.join("result.txt")).assert_value(),
            "worker feature\n"
        );
        assert!(git_output(&self.repo.workspace, &["status", "--porcelain=v1"]).is_empty());
    }
}

#[tokio::test]
async fn push_publishes_the_admitted_candidate_without_integrating_target_drift() {
    let (fixture, authority, adapter) = UpdatedTarget::harness(Script::NoCi);

    let published = run_with_adapter(fixture.request(DeliveryMode::Push), adapter).await;

    let receipt = assert_delivery_signal(&published.outcome, DELIVERY_PUSHED_LABEL);
    assert_eq!(authority.base_observations.load(Ordering::SeqCst), 0);
    assert!(authority.review_requests().is_empty());
    let head = receipt["headRevision"]
        .as_str()
        .expect("push head revision");
    assert_eq!(fixture.head(), head);
    assert_eq!(
        git_output(
            &fixture.repo.remote,
            &[
                "rev-parse",
                &format!(
                    "refs/heads/{}",
                    delivery_head_branch(&RunId::new("updated-target-before-push"))
                )
            ]
        ),
        head
    );
    assert_eq!(
        fs::read_to_string(fixture.repo.workspace.join(WORKFLOW)).assert_value(),
        "name: original CI\n"
    );
    assert!(
        !Command::new("git")
            .args(["merge-base", "--is-ancestor", &fixture.revision, head])
            .current_dir(&fixture.repo.workspace)
            .status()
            .assert_value()
            .success()
    );
}

#[tokio::test]
async fn reviewed_candidate_survives_target_advances_before_pr_and_merge_delivery() {
    for mode in [DeliveryMode::PullRequestV2, DeliveryMode::MergeV3] {
        let (mut fixture, authority, adapter) = UpdatedTarget::harness(Script::NoCi);
        commit_all(&fixture.repo.workspace, "reviewed feature");
        let reviewed_head = fixture.head();
        for n in 0..3 {
            fixture.advance(&format!("name: upstream CI {n}\n"));
        }

        let published = run_with_adapter(fixture.request(mode), adapter).await;

        let receipt = assert_delivery_signal(&published.outcome, mode.success_outcome());
        assert_eq!(receipt["headRevision"], reviewed_head);
        fixture.assert_unchanged_candidate(&reviewed_head);
        fixture.assert_review_baseline(&published.outcome);
        assert_eq!(authority.base_observations.load(Ordering::SeqCst), 1);
        assert_eq!(authority.review_requests().len(), 1);
    }
}

#[tokio::test]
async fn existing_local_remote_branch_preserves_reviewed_work_when_target_advances() {
    for adopting in [false, true] {
        for mode in [DeliveryMode::PullRequest, DeliveryMode::Merge] {
            let fixture = UpdatedTarget::new();
            let branch = "feature/existing";
            git(&fixture.repo.workspace, &["checkout", "-b", branch]);
            git(&fixture.repo.workspace, &["push", "origin", branch]);
            let authority = Arc::new(FakeGitHub::new(fixture.repo.remote.clone(), Script::NoCi));
            let adapter = Arc::new(NativeV2DeliveryAdapter::new(
                NativeV2DeliveryConfig {
                    local_branch: Some(branch.to_owned()),
                    delivery_run_id: RunId::new("updated-target-before-push"),
                    adopt_existing_delivery: adopting,
                    git_identity: None,
                    commit_identity: None,
                    commit_co_author: None,
                    workspace: fixture.repo.workspace.clone(),
                    git_program: "/usr/bin/git".into(),
                    target: target(&fixture.repo),
                    poll: DeliveryPollPolicy::new(3, Duration::ZERO).assert_value(),
                },
                authority.clone(),
            ));

            let delivered = run_with_adapter(fixture.request(mode), adapter).await;
            let receipt = assert_delivery_signal(&delivered.outcome, mode.success_outcome());
            fixture.assert_unchanged_candidate(receipt["headRevision"].as_str().assert_value());
            assert_eq!(authority.base_observations.load(Ordering::SeqCst), 1);
            assert_eq!(
                git_output(&fixture.repo.remote, &["rev-parse", branch]),
                fixture.head()
            );
            assert_eq!(
                git_output(
                    &fixture.repo.workspace,
                    &["symbolic-ref", "--short", "HEAD"]
                ),
                branch
            );
        }
    }
}

#[tokio::test]
async fn retrying_the_target_read_preserves_the_candidate() {
    let (fixture, authority, adapter) = UpdatedTarget::harness(Script::TargetReadOnceUnavailable);

    let result = run_with_adapter(fixture.request(DeliveryMode::PullRequestV2), adapter).await;

    let receipt = assert_delivery_signal(&result.outcome, DELIVERY_READY_LABEL);
    fixture.assert_unchanged_candidate(receipt["headRevision"].as_str().assert_value());
    assert_eq!(authority.base_observations.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn ci_failure_compares_against_the_candidates_base() {
    let (fixture, _, adapter) = UpdatedTarget::harness(Script::CiFailed);

    let result = run_with_adapter(fixture.request(DeliveryMode::MergeV3), adapter).await;

    assert_delivery_signal(&result.outcome, DELIVERY_CI_FAILED_LABEL);
    fixture.assert_review_baseline(&result.outcome);
    fixture.assert_unchanged_candidate(&fixture.head());
}

#[tokio::test]
async fn failed_conflict_materialization_does_not_reuse_the_previous_review_baseline() {
    let (fixture, _, adapter) =
        UpdatedTarget::harness(Script::ConflictMaterializationFailsAfterMutation);
    let mode = DeliveryMode::Merge;
    let failure = run_with_adapter(fixture.request(mode), adapter).await;

    assert_delivery_signal(&failure.outcome, DELIVERY_REPAIR_REQUIRED_LABEL);
    let merge_head = git_output(&fixture.repo.workspace, &["rev-parse", "MERGE_HEAD"]);
    assert_ne!(merge_head, fixture.revision);
    assert!(!git_output(&fixture.repo.workspace, &["ls-files", "--unmerged"]).is_empty());
    let diagnostic = outcome_diagnostic(&failure.outcome);
    assert!(
        diagnostic.contains("reviewBaseRevision: unavailable"),
        "{diagnostic}"
    );
    assert!(!diagnostic.contains(&format!("reviewBaseRevision: {}", fixture.revision)));
}

#[tokio::test]
async fn changed_conflict_observation_retains_the_confirmed_review_baseline() {
    let (fixture, authority, adapter) = UpdatedTarget::harness(Script::StaleConflictThenMerges);
    let mode = DeliveryMode::Merge;
    let completed = run_with_adapter(fixture.request(mode), adapter).await;

    assert_delivery_signal(&completed.outcome, DELIVERY_MERGED_LABEL);
    fixture.assert_review_baseline(&completed.outcome);
    assert_eq!(
        authority.conflict_materializations.load(Ordering::SeqCst),
        1
    );
}
