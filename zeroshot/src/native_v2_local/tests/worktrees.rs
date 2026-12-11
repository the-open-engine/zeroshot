use super::*;
use crate::native_v2_candidate::test_support::{TestGitRepository, git_output};
use crate::native_v2_cli::LocalWorktreeBase;
use crate::native_v2_local::workspace::{attach_run_branch, create_run_worktree, prepare_branch_source};

fn prepared(
    repo: &TestGitRepository,
    mode: Option<crate::native_v2_delivery::DeliveryMode>,
) -> PreparedLocalRun {
    let mut request = local_request(RunId::new("local-worktree-contract"));
    request.source = Some(crate::native_v2_cli::NamedRunSource {
        resolved: serde_json::from_value(json!({
            "repository":"open-engine/zeroshot", "branch":"main", "revision":repo.base,
            "remote":{"url":"https://github.com/open-engine/zeroshot.git", "forge":{"provider":"source.github","baseUrl":"https://github.com","repository":"open-engine/zeroshot"}}
        }))
        .assert_value(),
        dirty: false,
    });
    if let Some(mode) = mode {
        let mut node = crate::native_v2_candidate::test_support::git_delivery_node();
        node["worker"] = json!(mode.worker_ref());
        request.intent.graph = full_graph(vec![node, success_node()]);
    }
    prepare_local_run(request, &repo.workspace, Path::new("git")).assert_value()
}

fn redirect_remote(repo: &TestGitRepository) {
    git(
        &repo.workspace,
        &[
            "config",
            &format!("url.{}.insteadOf", repo.remote.display()),
            "https://github.com/open-engine/zeroshot.git",
        ],
    );
}

fn commit(repo: &TestGitRepository, message: &str) -> String {
    git(
        &repo.workspace,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-am",
            message,
        ],
    );
    git_output(&repo.workspace, &["rev-parse", "HEAD"])
}

fn oversized_worktree_listing(repo: &TestGitRepository) {
    for index in 0..96 {
        let path = repo
            .root
            .child(&format!("padding-{index:03}-{}", "x".repeat(120)));
        git(
            &repo.workspace,
            &[
                "worktree",
                "add",
                "--detach",
                "--no-checkout",
                path.to_str().assert_value(),
                &repo.base,
            ],
        );
    }
    assert!(worktree_listing(repo).len() > MAX_GIT_OUTPUT_BYTES);
}

fn worktree_listing(repo: &TestGitRepository) -> Vec<u8> {
    let output = Command::new("git")
        .arg("-C")
        .arg(&repo.workspace)
        .args(["worktree", "list", "--porcelain", "-z"])
        .output()
        .assert_value();
    assert!(output.status.success());
    output.stdout
}

fn listed_worktree_owner(listing: &[u8], branch: &str) -> (usize, PathBuf) {
    let reference = format!("branch refs/heads/{branch}");
    let mut offset = 0;
    for record in std::str::from_utf8(listing)
        .assert_value()
        .split_inclusive("\0\0")
    {
        let mut fields = record.split('\0');
        let path = fields
            .next()
            .assert_value()
            .strip_prefix("worktree ")
            .assert_value();
        if fields.any(|field| field == reference) {
            return (offset, PathBuf::from(path));
        }
        offset += record.len();
    }
    panic!("no worktree owns {branch}");
}

#[test]
fn resume_attaches_the_owning_checkout_with_an_oversized_worktree_listing() {
    let repo = TestGitRepository::candidate();
    oversized_worktree_listing(&repo);
    #[cfg(unix)]
    let retained = repo.root.child("zz retained checkout\nwith newline");
    #[cfg(not(unix))]
    let retained = repo.root.child("zz retained checkout");
    let branch = "zeroshot/large-list-owner";
    git(
        &repo.workspace,
        &[
            "worktree",
            "add",
            "-b",
            branch,
            retained.to_str().assert_value(),
        ],
    );
    // Equivalent directory spellings must identify the owning checkout.
    attach_run_branch(&retained.join("."), Path::new("git"), branch).assert_value();
    git(&retained, &["checkout", "--detach"]);
    assert!(source::verified_detached_branch(
        &retained,
        Path::new("git"),
        branch
    ));
    attach_run_branch(&retained, Path::new("git"), branch).assert_value();
    assert_eq!(
        git_output(&retained, &["symbolic-ref", "--short", "HEAD"]),
        branch
    );
}

#[test]
fn missing_registered_checkouts_still_own_their_branches() {
    let repo = TestGitRepository::candidate();
    let owner = repo.root.child("missing owner");
    let branch = "zeroshot/missing-owner";
    git(
        &repo.workspace,
        &[
            "worktree",
            "add",
            "-b",
            branch,
            owner.to_str().assert_value(),
        ],
    );
    let (_, listed_owner) = listed_worktree_owner(&worktree_listing(&repo), branch);
    assert_eq!(
        std::fs::canonicalize(&listed_owner).assert_value(),
        std::fs::canonicalize(&owner).assert_value()
    );
    std::fs::remove_dir_all(&owner).assert_value();
    assert_eq!(
        crate::native_v2_local::workspace::branch_owner_elsewhere(
            &repo.workspace,
            Path::new("git"),
            branch
        )
        .assert_value(),
        Some(listed_owner),
    );
    assert!(!source::verified_detached_branch(
        &repo.workspace,
        Path::new("git"),
        branch
    ));
    assert!(matches!(
        attach_run_branch(&repo.workspace, Path::new("git"), branch),
        Err(LocalCompositionError::Worktree(_))
    ));
}

#[cfg(unix)]
#[test]
fn worktree_ownership_drains_fragmented_output_and_preserves_git_failures() {
    use crate::native_v2_local::workspace::branch_owner_elsewhere;
    use openengine_cluster_testkit::fixture::{python3_script, write_executable};
    let root = TestDirectory::new("streaming-worktree-git");
    let program = root.child("git-fixture");
    let marker = root.child("drained");
    let owner = root.child("other checkout\nwith newline");
    for exit in [0, 1] {
        let script = python3_script(&format!(
            r#"#!/usr/bin/env python3
import os
from pathlib import Path
record = b'worktree ' + os.fsencode({owner:?}) + b'\0branch refs/heads/run\0\0'
for byte in record:
    os.write(1, bytes([byte]))
for _ in range(10000):
    os.write(1, b'worktree /unused\0detached\0\0')
Path({marker:?}).write_text('finished')
raise SystemExit({exit})
"#,
            owner = owner.to_str().assert_value(),
            marker = marker.to_str().assert_value()
        ));
        write_executable(&program, script.as_bytes(), 0o700).assert_value();
        let result = branch_owner_elsewhere(root.path(), &program, "run");
        assert_eq!(std::fs::read_to_string(&marker).assert_value(), "finished");
        if exit == 0 {
            assert_eq!(result.assert_value(), Some(owner.clone()));
        } else {
            assert!(matches!(result, Err(LocalCompositionError::Workspace)));
        }
        std::fs::remove_file(&marker).assert_value();
    }
    assert!(matches!(
        branch_owner_elsewhere(root.path(), &root.child("missing-git"), "run"),
        Err(LocalCompositionError::Workspace)
    ));
}

#[cfg(unix)]
#[test]
fn worktree_ownership_rejects_malformed_records_and_drains_before_returning() {
    use crate::native_v2_local::workspace::branch_owner_elsewhere;
    use openengine_cluster_testkit::fixture::{python3_script, write_executable};
    let root = TestDirectory::new("malformed-worktree-git");
    let program = root.child("git-fixture");
    let marker = root.child("drained");
    for invalid in [
        b"HEAD invalid\0\0".to_vec(),
        b"worktree \0\0".to_vec(),
        b"worktree /other\0branch refs/heads/run\0\0invalid\0\0".to_vec(),
        b"worktree /\xff\0\0".to_vec(),
        vec![b'x'; MAX_GIT_OUTPUT_BYTES + 1],
    ] {
        let script = python3_script(&format!(
            r#"#!/usr/bin/env python3
import os
from pathlib import Path
os.write(1, bytes({invalid:?}))
for _ in range(10000):
    os.write(1, b'worktree /unused\0detached\0\0')
Path({marker:?}).write_text('finished')
"#,
            marker = marker.to_str().assert_value()
        ));
        write_executable(&program, script.as_bytes(), 0o700).assert_value();
        assert!(branch_owner_elsewhere(root.path(), &program, "run").is_err());
        assert_eq!(std::fs::read_to_string(&marker).assert_value(), "finished");
        std::fs::remove_file(&marker).assert_value();
    }
}

async fn assert_overlapping_worktree_root_is_untouched(repo: &TestGitRepository, state: &Path) {
    let snapshot = || {
        [
            git_output(&repo.workspace, &["symbolic-ref", "HEAD"]),
            git_output(&repo.workspace, &["rev-parse", "HEAD"]),
            git_output(&repo.workspace, &["ls-files", "--stage"]),
            git_output(&repo.workspace, &["status", "--porcelain=v1"]),
            git_output(&repo.workspace, &["show-ref"]),
            git_output(&repo.workspace, &["worktree", "list", "--porcelain"]),
            std::fs::read_to_string(repo.workspace.join("README.md")).assert_value(),
        ]
    };
    let before = snapshot();
    #[cfg(unix)]
    let permissions = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(&repo.workspace)
            .assert_value()
            .permissions()
            .mode()
    };
    let mut prepared = prepared(repo, None);
    let invoking = prepared.workspace.clone();
    // The state itself is disjoint: only its derived worktree root collides with the checkout.
    workspace::validate_workspace_state(&repo.workspace, state).assert_value();
    prepare_branch_source(
        &mut prepared,
        Some(LocalWorktreeBase::Local),
        Path::new("git"),
        state,
    )
    .await
    .assert_value();
    assert!(matches!(
        create_run_worktree(&mut prepared, Path::new("git"), state).await,
        Err(LocalCompositionError::WorkspaceStateOverlap { .. })
    ));
    assert_eq!(snapshot(), before);
    assert_eq!(prepared.workspace, invoking);
    assert!(prepared.invoking_workspace.is_none());
    assert!(!repo.workspace.join(prepared.run_id.as_str()).exists());
    assert!(!state.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&repo.workspace)
                .assert_value()
                .permissions()
                .mode(),
            permissions
        );
    }
}

#[tokio::test]
async fn overlapping_worktree_root_is_rejected_before_preparation() {
    for layout in ["state-worktrees", "state-worktrees/nested"] {
        let mut repo = TestGitRepository::candidate();
        let checkout = repo.root.child(layout);
        std::fs::create_dir_all(checkout.parent().assert_value()).assert_value();
        std::fs::rename(&repo.workspace, &checkout).assert_value();
        repo.workspace = checkout;
        let state = repo.root.child("state");
        assert_overlapping_worktree_root_is_untouched(&repo, &state).await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_worktree_root_is_rejected_before_preparation() {
    let repo = TestGitRepository::candidate();
    std::os::unix::fs::symlink(&repo.workspace, repo.root.child("state-worktrees")).assert_value();
    let state = repo.root.child("state");
    assert_overlapping_worktree_root_is_untouched(&repo, &state).await;
}

#[tokio::test]
async fn local_and_remote_worktree_bases_preserve_the_invoking_checkout() {
    for base in [LocalWorktreeBase::Local, LocalWorktreeBase::Remote] {
        let repo = TestGitRepository::candidate();
        git(
            &repo.workspace,
            &["checkout", "-b", "feature/local", "--track", "origin/main"],
        );
        std::fs::write(repo.workspace.join("README.md"), "committed but unpushed\n").assert_value();
        let local = commit(&repo, "local commit");
        let mut prepared = prepared(&repo, None);
        prepared.submission.source.as_mut().unwrap().revision =
            openengine_cluster_protocol::SourceRevisionId::new(local.clone()).assert_value();
        redirect_remote(&repo);
        // Dirty/untracked resources are allowed without delivery and must never enter the new worktree.
        std::fs::write(repo.workspace.join(".gitignore"), "node_modules/\n.env\n").assert_value();
        std::fs::create_dir(repo.workspace.join("node_modules")).assert_value();
        std::fs::write(repo.workspace.join(".env"), "private resource").assert_value();
        std::fs::write(repo.workspace.join("untracked"), "resource").assert_value();
        git(&repo.workspace, &["add", ".gitignore"]);
        let index = git_output(&repo.workspace, &["write-tree"]);
        let status = git_output(&repo.workspace, &["status", "--porcelain=v1"]);
        let state = repo.root.child("state");
        prepare_branch_source(&mut prepared, Some(base), Path::new("git"), &state)
            .await
            .assert_value();
        let expected = if base == LocalWorktreeBase::Local {
            &local
        } else {
            &repo.base
        };
        assert_eq!(
            prepared
                .submission
                .source
                .as_ref()
                .unwrap()
                .revision
                .as_str(),
            expected
        );
        create_run_worktree(&mut prepared, Path::new("git"), &state)
            .await
            .assert_value();
        assert_ne!(prepared.workspace, repo.workspace);
        let branch = prepared.local_branch.as_ref().unwrap();
        assert!(branch.starts_with("zeroshot/v2-"));
        assert_eq!(
            git_output(&prepared.workspace, &["rev-parse", "HEAD"]),
            *expected
        );
        assert_eq!(
            git_output(&prepared.workspace, &["symbolic-ref", "--short", "HEAD"]),
            *branch
        );
        for name in ["node_modules", ".env", "untracked", ".gitignore"] {
            assert!(!prepared.workspace.join(name).exists());
        }
        std::fs::write(prepared.workspace.join("README.md"), "run change\n").assert_value();
        git(
            &prepared.workspace,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-am",
                "run change",
            ],
        );
        let transport = crate::native_v2_delivery::transport::GitTransport::new(
            crate::native_v2_delivery::transport::GitTransportConfig {
                git_program: "git".into(),
                workspace: prepared.workspace.clone(),
                home_directory: state.clone(),
                private_directory: state,
                identity: None,
                local_environment: Some(prepared.native_environment.clone()),
                deadline: std::time::Duration::from_secs(30),
            },
            &repo.remote,
        );
        let head = git_output(&prepared.workspace, &["rev-parse", "HEAD"]);
        transport
            .push(
                branch,
                &head,
                crate::source_code_provider::SourceDeliveryCredential::token(""),
            )
            .await
            .assert_value();
        assert_eq!(git_output(&repo.remote, &["rev-parse", branch]), head);
        assert_eq!(git_output(&repo.workspace, &["rev-parse", "HEAD"]), local);
        assert_eq!(
            git_output(&repo.workspace, &["symbolic-ref", "--short", "HEAD"]),
            "feature/local"
        );
        assert_eq!(git_output(&repo.workspace, &["write-tree"]), index);
        assert_eq!(
            git_output(&repo.workspace, &["status", "--porcelain=v1"]),
            status
        );
        assert!(prepared.workspace.is_dir());
    }
}

#[tokio::test]
async fn remote_base_requires_an_upstream_and_review_targets_distinguish_modes() {
    use crate::native_v2_delivery::DeliveryMode;
    let repo = TestGitRepository::candidate();
    git(&repo.workspace, &["checkout", "-b", "feature/new"]);
    let mut run = prepared(&repo, Some(DeliveryMode::PullRequest));
    redirect_remote(&repo);
    let state = repo.root.child("state");
    assert!(matches!(
        prepare_branch_source(
            &mut run,
            Some(LocalWorktreeBase::Remote),
            Path::new("git"),
            &state
        )
        .await,
        Err(LocalCompositionError::MissingWorktreeUpstream)
    ));
    for mode in [DeliveryMode::PullRequest, DeliveryMode::Merge] {
        let mut run = prepared(&repo, Some(mode));
        prepare_branch_source(&mut run, None, Path::new("git"), &state)
            .await
            .assert_value();
        assert_eq!(run.local_branch.as_deref(), Some("feature/new"));
        assert_eq!(
            run.submission.source.as_ref().unwrap().branch.as_str(),
            "main"
        );
        git(&repo.workspace, &["checkout", "main"]);
        let mut run = prepared(&repo, Some(mode));
        let error = prepare_branch_source(&mut run, None, Path::new("git"), &state)
            .await
            .expect_err("target branch must refuse");
        let message = error.to_string();
        assert!(
            message.contains("main")
                && message.contains("feature branch")
                && message.contains("--worktree")
        );
        prepare_branch_source(
            &mut run,
            Some(LocalWorktreeBase::Local),
            Path::new("git"),
            &state,
        )
        .await
        .assert_value();
        git(&repo.workspace, &["checkout", "feature/new"]);
    }
}

#[test]
fn detached_resume_reattaches_the_run_branch_without_rewinding_it() {
    let repo = TestGitRepository::candidate();
    git(&repo.workspace, &["checkout", "-b", "feature/resume"]);
    std::fs::write(repo.workspace.join("README.md"), "later commit\n").assert_value();
    let live = commit(&repo, "later");
    git(&repo.workspace, &["checkout", "--detach", &repo.base]);
    let message = source::attached_branch(&repo.workspace, Path::new("git"))
        .expect_err("detached")
        .to_string();
    assert!(message.contains("HEAD is detached") && message.contains("git switch feature/resume"));
    attach_run_branch(&repo.workspace, Path::new("git"), "feature/resume").assert_value();
    assert_eq!(
        git_output(&repo.workspace, &["symbolic-ref", "--short", "HEAD"]),
        "feature/resume"
    );
    assert_eq!(git_output(&repo.workspace, &["rev-parse", "HEAD"]), live);
    assert_eq!(
        std::fs::read_to_string(repo.workspace.join("README.md")).assert_value(),
        "base\n"
    );
}

#[tokio::test]
async fn same_named_tags_preserve_the_admitted_branch_and_attached_or_detached_resume() {
    for tag_before_admission in [false, true] {
        let repo = TestGitRepository::candidate();
        let branch = "feature/same";
        let reference = format!("refs/heads/{branch}");
        git(
            &repo.workspace,
            &["checkout", "-b", branch, "--track", "origin/main"],
        );
        if tag_before_admission {
            git(&repo.workspace, &["tag", branch]);
        }
        let mut run = prepared(&repo, Some(crate::native_v2_delivery::DeliveryMode::Push));
        prepare_branch_source(&mut run, None, Path::new("git"), &repo.root.child("state"))
            .await
            .assert_value();
        assert_eq!(run.local_branch.as_deref(), Some(branch));
        if !tag_before_admission {
            git(&repo.workspace, &["tag", branch]);
        }
        let index = git_output(&repo.workspace, &["write-tree"]);
        for detached in [false, true] {
            if detached {
                git(&repo.workspace, &["checkout", "--detach", &repo.base]);
            }
            attach_run_branch(
                &repo.workspace,
                Path::new("git"),
                run.local_branch.as_deref().unwrap(),
            )
            .assert_value();
            assert_eq!(
                source::attached_branch(&repo.workspace, Path::new("git")).assert_value(),
                branch
            );
            assert_eq!(
                git_output(&repo.workspace, &["symbolic-ref", "HEAD"]),
                reference
            );
            assert_eq!(
                git_output(&repo.workspace, &["rev-parse", "HEAD"]),
                repo.base
            );
            assert_eq!(git_output(&repo.workspace, &["write-tree"]), index);
            assert!(git_output(&repo.workspace, &["status", "--porcelain=v1"]).is_empty());
        }
    }
}

#[test]
fn resume_refuses_a_branch_owned_by_another_checkout_without_changing_either() {
    for main_checkout in [false, true] {
        let repo = TestGitRepository::candidate();
        let branch = "zeroshot/v2-retained";
        let retained = repo.root.child("retained worktree");
        git(
            &repo.workspace,
            &[
                "worktree",
                "add",
                "-b",
                branch,
                retained.to_str().assert_value(),
                &repo.base,
            ],
        );
        git(&retained, &["checkout", "--detach"]);
        if !main_checkout {
            oversized_worktree_listing(&repo);
        }
        let owner = if main_checkout {
            git(&repo.workspace, &["checkout", branch]);
            repo.workspace.clone()
        } else {
            #[cfg(unix)]
            let owner = repo.root.child("zz other checkout\nwith newline");
            #[cfg(not(unix))]
            let owner = repo.root.child("zz other checkout");
            git(
                &repo.workspace,
                &["worktree", "add", owner.to_str().assert_value(), branch],
            );
            owner
        };
        if !main_checkout {
            let listing = worktree_listing(&repo);
            let (offset, listed_owner) = listed_worktree_owner(&listing, branch);
            assert_eq!(
                std::fs::canonicalize(&listed_owner).assert_value(),
                std::fs::canonicalize(&owner).assert_value()
            );
            assert!(
                offset > MAX_GIT_OUTPUT_BYTES,
                "owner record starts at {offset}"
            );
            assert!(!source::verified_detached_branch(
                &retained,
                Path::new("git"),
                branch
            ));
        }
        // The other checkout can advance the shared tip while the run remains detached.
        std::fs::write(owner.join("README.md"), "later shared commit\n").assert_value();
        git(
            &owner,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-am",
                "later commit",
            ],
        );
        let live = git_output(&owner, &["rev-parse", "HEAD"]);
        for checkout in [&retained, &owner] {
            std::fs::write(checkout.join("README.md"), "staged candidate\n").assert_value();
            git(checkout, &["add", "README.md"]);
            std::fs::write(checkout.join("README.md"), "unstaged candidate\n").assert_value();
        }
        let snapshot = |checkout: &Path| {
            let index = git_output(
                checkout,
                &["rev-parse", "--path-format=absolute", "--git-path", "index"],
            );
            let head = git_output(
                checkout,
                &["rev-parse", "--path-format=absolute", "--git-path", "HEAD"],
            );
            (
                std::fs::read(head).assert_value(),
                std::fs::read(index).assert_value(),
                std::fs::read(checkout.join("README.md")).assert_value(),
                git_output(checkout, &["show-ref"]),
            )
        };
        let retained_before = snapshot(&retained);
        let owner_before = snapshot(&owner);
        let error = attach_run_branch(&retained, Path::new("git"), branch)
            .expect_err("another checkout owns the run branch")
            .to_string();
        let expected_owner = std::fs::canonicalize(&owner).assert_value();
        assert!(
            error.contains(branch) && error.contains(expected_owner.to_str().assert_value()),
            "{error}"
        );
        assert_eq!(snapshot(&retained), retained_before);
        assert_eq!(snapshot(&owner), owner_before);

        // Explicitly releasing ownership permits attachment, without rewinding the shared tip.
        git(&owner, &["checkout", "--detach"]);
        attach_run_branch(&retained, Path::new("git"), branch).assert_value();
        assert_eq!(
            git_output(&retained, &["symbolic-ref", "--short", "HEAD"]),
            branch
        );
        assert_eq!(git_output(&retained, &["rev-parse", "HEAD"]), live);
        let after = snapshot(&retained);
        assert_eq!(after.1, retained_before.1);
        assert_eq!(after.2, retained_before.2);
        assert_eq!(after.3, retained_before.3);
    }
}

#[tokio::test]
async fn a_worktree_without_delivery_needs_no_remote() {
    let repo = TestGitRepository::candidate();
    git(&repo.workspace, &["remote", "remove", "origin"]);
    let mut request = local_request(RunId::new("source-less-worktree"));
    request.worktree = Some(LocalWorktreeBase::Local);
    let mut prepared = prepare_local_run(request, &repo.workspace, Path::new("git")).assert_value();
    let state = repo.root.child("state");
    prepare_branch_source(
        &mut prepared,
        Some(LocalWorktreeBase::Local),
        Path::new("git"),
        &state,
    )
    .await
    .assert_value();
    assert!(prepared.submission.source.is_none());
    assert_eq!(
        prepared.workspace_revision.as_ref().unwrap().as_str(),
        repo.base
    );
    create_run_worktree(&mut prepared, Path::new("git"), &state)
        .await
        .assert_value();
    assert_eq!(
        git_output(&prepared.workspace, &["rev-parse", "HEAD"]),
        repo.base
    );
}

#[test]
fn detached_restore_refusal_names_the_last_attached_destination() {
    let repo = TestGitRepository::candidate();
    git(&repo.workspace, &["checkout", "-b", "feature/restored"]);
    // Legacy checkpoint restore wrote the commit directly, without a checkout reflog entry.
    std::fs::write(repo.workspace.join(".git/HEAD"), format!("{}\n", repo.base)).assert_value();
    let message = source::attached_branch(&repo.workspace, Path::new("git"))
        .expect_err("detached restored HEAD")
        .to_string();
    assert!(
        message.contains("HEAD is detached") && message.contains("git switch feature/restored"),
        "{message}"
    );
}
