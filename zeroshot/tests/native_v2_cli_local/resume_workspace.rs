//! Local recovery uses the checkout as it is now, so work done after a failure survives a
//! restart and a selected checkpoint alike. Only `--discard-workspace-changes` restores the
//! selected checkpoint's files.

use super::*;

const IGNORED: &str = "build.log";

#[tokio::test(flavor = "multi_thread")]
async fn explicit_restart_keeps_the_work_done_after_a_failure() {
    let fixture = LocalFixture::new();
    ignore_build_logs(&fixture);
    let failed = fixture.failed_run("Plain resume keeps later work").await;
    assert!(
        fixture
            .run_storage(&failed)
            .join("checkpoints")
            .join("latest.json")
            .is_file(),
        "precondition: the failed run published a latest snapshot"
    );
    let work = LaterWork::record(&fixture);

    let resumed = fixture
        .json(&["resume", &failed, "--restart"], "finish")
        .await;
    let successor = resumed
        .assert_key("currentPartId")
        .as_str()
        .assert_value_with("successor part identity")
        .to_owned();
    fixture.wait_succeeded(&successor, "finish").await;

    work.assert_kept(&fixture);
    let turns = fs::read_to_string(fixture.repository.join("local-session.args"))
        .assert_value_with("local session arguments");
    assert!(
        turns.lines().any(|line| line == "mode=finish"),
        "the successor did not restart the graph at its worker:\n{turns}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn checkpoint_selection_keeps_the_work_done_after_a_failure() {
    let fixture = LocalFixture::new();
    ignore_build_logs(&fixture);
    let failed = fixture
        .failed_run("Checkpoint selection keeps later work")
        .await;
    let checkpoint_id = worker_checkpoint(&fixture, &failed).await;
    let work = LaterWork::record(&fixture);

    let resumed = fixture
        .json(
            &["resume", &failed, "--from-checkpoint", &checkpoint_id],
            "finish",
        )
        .await;
    assert_eq!(resumed["runId"], failed);
    let successor = resumed
        .assert_key("currentPartId")
        .as_str()
        .assert_value_with("successor part identity")
        .to_owned();
    fixture.wait_succeeded(&successor, "finish").await;

    work.assert_kept(&fixture);
    let turns = fs::read_to_string(fixture.repository.join("local-session.args"))
        .assert_value_with("local session arguments");
    assert!(
        turns.lines().any(|line| line == "mode=finish"),
        "the successor did not run the selected worker again:\n{turns}"
    );
    assert_eq!(
        fixture
            .json(&["list"], "finish")
            .await
            .assert_key("runs")
            .as_array()
            .assert_value_with("run list")
            .len(),
        1,
        "selecting a checkpoint created another run"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn checkpoint_discard_restores_its_files_and_keeps_the_branch() {
    let fixture = LocalFixture::new();
    ignore_build_logs(&fixture);
    let snapshot_index = git(&fixture.repository, &["ls-files", "--stage"]);
    let failed = fixture
        .failed_run("Checkpoint discard restores files")
        .await;
    let checkpoint_id = worker_checkpoint(&fixture, &failed).await;
    let work = LaterWork::record(&fixture);

    let restored = fixture
        .json(
            &[
                "resume",
                &failed,
                "--from-checkpoint",
                &checkpoint_id,
                "--discard-workspace-changes",
            ],
            "finish",
        )
        .await;
    let successor = restored
        .assert_key("currentPartId")
        .as_str()
        .assert_value_with("successor part identity")
        .to_owned();
    fixture.wait_succeeded(&successor, "finish").await;
    let repository = &fixture.repository;
    for later in ["fix.txt", "staged.txt", "untracked.txt", IGNORED] {
        assert!(!repository.join(later).exists(), "the discard kept {later}");
    }
    assert_eq!(
        fs::read_to_string(repository.join("seed.txt")).assert_value_with("restored seed"),
        "seed\n"
    );
    // Restore the checkpoint's files and index while keeping HEAD attached at the live branch
    // tip. Neither the invoking branch nor any shared ref is rewound to the snapshot.
    assert_eq!(git(repository, &["ls-files", "--stage"]), snapshot_index);
    assert_eq!(git(repository, &["rev-parse", "HEAD"]), work.head);
    assert_eq!(
        git(repository, &["symbolic-ref", "HEAD"]),
        "refs/heads/feature/local"
    );
    assert_eq!(
        git(repository, &["rev-parse", "refs/heads/feature/local"]),
        work.head
    );
}

async fn worker_checkpoint(fixture: &LocalFixture, run: &str) -> String {
    fixture
        .checkpoints(run)
        .await
        .iter()
        .find(|checkpoint| checkpoint.assert_key("node") == "worker")
        .assert_value_with("the failed run captured a worker checkpoint")
        .assert_key("checkpointId")
        .as_str()
        .assert_value_with("checkpoint identity")
        .to_owned()
}

fn ignore_build_logs(fixture: &LocalFixture) {
    fs::write(
        fixture.repository.join(".gitignore"),
        format!("{IGNORED}\n"),
    )
    .assert_value_with("write ignore rules");
    git(&fixture.repository, &["add", ".gitignore"]);
    git(&fixture.repository, &["commit", "-m", "ignore build logs"]);
}

/// Work a user does in the retained checkout after the failure.
struct LaterWork {
    head: String,
    index: String,
    status: String,
}

impl LaterWork {
    fn record(fixture: &LocalFixture) -> Self {
        let repository = &fixture.repository;
        fs::write(repository.join("fix.txt"), "committed fix\n").assert_value_with("write fix");
        git(repository, &["add", "fix.txt"]);
        git(repository, &["commit", "-m", "fix after the failure"]);
        fs::write(repository.join("staged.txt"), "staged\n").assert_value_with("write staged");
        git(repository, &["add", "staged.txt"]);
        fs::write(repository.join("seed.txt"), "unstaged edit\n").assert_value_with("edit seed");
        fs::write(repository.join("untracked.txt"), "untracked\n")
            .assert_value_with("write untracked");
        fs::write(repository.join(IGNORED), "ignored\n").assert_value_with("write ignored");
        Self {
            head: git(repository, &["rev-parse", "HEAD"]),
            index: git(repository, &["ls-files", "--stage"]),
            status: workspace_status(repository),
        }
    }

    fn assert_kept(&self, fixture: &LocalFixture) {
        let repository = &fixture.repository;
        for (path, contents) in [
            ("fix.txt", "committed fix\n"),
            ("staged.txt", "staged\n"),
            ("seed.txt", "unstaged edit\n"),
            ("untracked.txt", "untracked\n"),
            (IGNORED, "ignored\n"),
        ] {
            assert_eq!(
                fs::read_to_string(repository.join(path)).ok().as_deref(),
                Some(contents),
                "the later work in {path} was not kept"
            );
        }
        assert_eq!(git(repository, &["rev-parse", "HEAD"]), self.head);
        assert_eq!(
            git(repository, &["symbolic-ref", "HEAD"]),
            "refs/heads/feature/local",
            "the checkout's branch was detached"
        );
        assert_eq!(git(repository, &["ls-files", "--stage"]), self.index);
        assert_eq!(workspace_status(repository), self.status);
    }
}

/// Coverage builds write LLVM profiles into the checkout, the working directory of every CLI and
/// controller process whose environment drops `LLVM_PROFILE_FILE`; they are not the user's work.
fn workspace_status(repository: &Path) -> String {
    git(
        repository,
        &[
            "status",
            "--porcelain",
            "--ignored",
            "--untracked-files=all",
            "--",
            ".",
            ":(exclude)*.profraw",
        ],
    )
}
