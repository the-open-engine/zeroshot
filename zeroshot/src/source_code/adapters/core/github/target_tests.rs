use std::{fs, path::PathBuf, time::Duration};

use openengine_cluster_testkit::assertions::{AssertError, AssertValue};

use super::*;
use crate::native_v2_candidate::test_support::{
    TestGitRepository, commit_all, git, git_output, path_text,
};

const TARGET_BRANCH: &str = "release/exact-case";

struct TargetFixture {
    repository: TestGitRepository,
    external: PathBuf,
    authority: GhCliDeliveryAuthority,
    git_program: PathBuf,
}

impl TargetFixture {
    fn new() -> Self {
        let repository = TestGitRepository::candidate();
        let external = repository.root.child("external");
        git(
            repository.root.path(),
            &["clone", path_text(&repository.remote), path_text(&external)],
        );
        let git_program = git_wrapper(&repository);
        let mut config = GhCliAuthorityConfig::hosted(repository.root.path().to_owned());
        config.git_program = git_program.clone();
        config.gh_program = repository.root.child("gh-target-ref");
        config.api_deadline = Duration::from_secs(10);
        config.push_deadline = config.api_deadline;
        let authority = GhCliDeliveryAuthority::new(config);
        Self {
            repository,
            external,
            authority,
            git_program,
        }
    }

    fn advance_target(&self, contents: &str) -> String {
        fs::write(self.external.join("README.md"), contents).assert_value();
        commit_all(&self.external, "upstream change");
        git(
            &self.external,
            &["push", "origin", "HEAD:release/exact-case"],
        );
        git_output(&self.external, &["rev-parse", "HEAD"])
    }

    fn respond_with_reference(&self, branch: &str, revision: &str) {
        let reference = json!({
            "ref": format!("refs/heads/{branch}"),
            "object": { "sha": revision, "type": "commit" },
        });
        self.repository.root.write_executable(
            "gh-target-ref",
            &format!(
                "#!/bin/sh\ncase \"$*\" in\n*repos/acme/project/git/ref/heads/release/exact-case*) printf '%s\\n' '{reference}' ;;\n*) exit 27 ;;\nesac\n"
            ),
        );
    }

    async fn observe_base(&self) -> Result<Option<String>, SourceDeliveryError> {
        let target = DeliveryTarget::new("acme/project", TARGET_BRANCH, &self.repository.base)
            .assert_value();
        self.authority
            .observe_review_base(
                &self.repository.workspace,
                &target,
                SourceDeliveryCredential::token("test-token"),
            )
            .await
    }
}

#[tokio::test]
async fn advancing_target_keeps_the_candidate_head_index_and_files() {
    let fixture = TargetFixture::new();
    let workspace = &fixture.repository.workspace;
    fs::write(workspace.join("README.md"), "candidate committed change\n").assert_value();
    commit_all(workspace, "candidate commit");
    fs::write(workspace.join("result.txt"), "staged candidate work\n").assert_value();
    git(workspace, &["add", "result.txt"]);
    fs::write(workspace.join("result.txt"), "unstaged candidate work\n").assert_value();
    let head = git_output(workspace, &["rev-parse", "HEAD"]);
    let index = fs::read(workspace.join(".git/index")).assert_value();
    let config = fs::read(workspace.join(".git/config")).assert_value();
    let mut captured = Vec::new();

    for upstream in ["first upstream commit\n", "second upstream commit\n"] {
        let revision = fixture.advance_target(upstream);
        fixture.respond_with_reference(TARGET_BRANCH, &revision);
        assert_eq!(
            fixture.observe_base().await.assert_value(),
            Some(fixture.repository.base.clone())
        );
        captured.push(revision);
        assert_eq!(git_output(workspace, &["rev-parse", "HEAD"]), head);
        assert_eq!(fs::read(workspace.join(".git/index")).assert_value(), index);
        assert_eq!(
            fs::read(workspace.join(".git/config")).assert_value(),
            config
        );
        assert_eq!(
            fs::read_to_string(workspace.join("README.md")).assert_value(),
            "candidate committed change\n"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("result.txt")).assert_value(),
            "unstaged candidate work\n"
        );
        assert!(!workspace.join(".git/MERGE_HEAD").exists());
        assert!(!workspace.join(".git/FETCH_HEAD").exists());
    }
    assert_transport_is_scoped(&fixture, &captured);
}

#[tokio::test]
async fn misleading_target_ref_is_refused_before_git_transport() {
    let fixture = TargetFixture::new();
    fixture.respond_with_reference("another-branch", &fixture.repository.base);
    let error = fixture.observe_base().await.assert_error();
    assert!(error.to_string().contains("ref name differs"), "{error}");
    assert!(!fixture.git_program.with_extension("capture").exists());
}

#[tokio::test]
async fn target_ref_failures_keep_provider_retry_classification() {
    let fixture = TargetFixture::new();
    for (status, retryable) in [(403, false), (503, true)] {
        fixture.repository.root.write_executable(
            "gh-target-ref",
            &format!("#!/bin/sh\nprintf 'gh: unavailable (HTTP {status})\\n' >&2\nexit 1\n"),
        );
        let error = fixture.observe_base().await.assert_error();
        assert_eq!(error.api_status(), Some(status));
        assert_eq!(error.retryable_operation(), retryable);
    }
    assert!(!fixture.git_program.with_extension("capture").exists());
}

fn git_wrapper(repository: &TestGitRepository) -> PathBuf {
    let remote = path_text(&repository.remote);
    assert!(!remote.contains('\''));
    repository.root.write_executable(
        "git-target-wrapper",
        &format!(
            r#"#!/bin/bash
set -eu
/usr/bin/printf 'token=%s\n' "${{GH_TOKEN-unset}}" >> "${{0}}.capture"
arguments=()
for argument in "$@"; do
  /usr/bin/printf 'arg=%s\n' "$argument" >> "${{0}}.capture"
  if [[ "$argument" == 'https://github.com/acme/project.git' ]]; then
    arguments+=('{remote}')
  else
    arguments+=("$argument")
  fi
done
exec /usr/bin/git "${{arguments[@]}}"
"#,
        ),
    )
}

fn assert_transport_is_scoped(fixture: &TargetFixture, captured: &[String]) {
    let capture = fs::read_to_string(fixture.git_program.with_extension("capture")).assert_value();
    let mut fetched = Vec::new();
    for invocation in capture.split("token=").filter(|part| !part.is_empty()) {
        if invocation.contains("arg=fetch\n") {
            assert!(invocation.starts_with("test-token\n"));
            assert!(invocation.contains("arg=--no-write-fetch-head\n"));
            let sha = captured
                .iter()
                .find(|sha| invocation.contains(&format!("arg={sha}\n")))
                .assert_value();
            fetched.push(sha.clone());
        } else {
            assert!(invocation.starts_with("unset\n"));
            assert!(
                invocation.contains("arg=merge-base\n") || invocation.contains("arg=cat-file\n"),
                "{invocation}"
            );
        }
    }
    assert_eq!(fetched, captured);
}
