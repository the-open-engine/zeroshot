use super::*;

fn output(repo: &TempRepo, query: &str) -> std::process::Output {
    std::process::Command::new(repo.root.path().join("gh-queue-driver"))
        .args(["api", "graphql", "-f", query])
        .env_clear()
        .env("HOME", repo.root.path())
        .output()
        .assert_value()
}

fn assert_response(repo: &TempRepo, query: &str, expected: &str) {
    let result = output(repo, query);
    assert!(
        result.status.success(),
        "{query}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        result.stdout,
        fs::read(repo.root.path().join(format!("{expected}.json"))).assert_value(),
        "{query}: expected {expected}"
    );
}

#[test]
fn padded_and_unpadded_counts_select_the_same_queue_events() {
    for padding in ["", "       "] {
        for mode in ["withdrawn", "missing", "stale_removal"] {
            let repo = TempRepo::delivery();
            fixture(&repo, mode);
            let program = repo.root.path().join("gh-queue-driver");
            let source = fs::read_to_string(&program).assert_value();
            write_executable(
                repo.root.path(),
                "wc",
                &format!(
                    "#!/bin/sh\nset -eu\ncount=$(/usr/bin/wc \"$@\")\nprintf '{padding}%s\\n' \"$((count))\"\n"
                ),
            );
            write_executable(
                repo.root.path(),
                "gh-queue-driver",
                &source.replace("/usr/bin/wc", "\"$HOME/wc\""),
            );
            let enqueue_log = repo.root.path().join("enqueues");
            let reads = repo.root.path().join("queue-reads");
            // Both an absent log and an empty log mean no enqueue has happened.
            assert_response(&repo, "query", "ready");
            fs::write(&enqueue_log, "").assert_value();
            assert_response(&repo, "query", "ready");
            assert!(!reads.exists());
            assert_response(&repo, "enqueuePullRequest", "enqueue");
            assert_eq!(enqueues(&repo), 1);

            for count in 1..=4 {
                fs::write(&enqueue_log, "call\n".repeat(count)).assert_value();
                for read in 2..=7 {
                    fs::write(&reads, "call\n".repeat(read)).assert_value();
                    let expected = if mode != "withdrawn" && (3..=6).contains(&read) {
                        "unavailable-removal".to_owned()
                    } else {
                        format!("removal-{count}")
                    };
                    assert_response(&repo, "query QueueOutcome(", &expected);
                    assert_eq!(
                        fs::read_to_string(&reads).assert_value().lines().count(),
                        read
                    );
                }
            }
            fs::write(&enqueue_log, "call\n").assert_value();
            for read in 0..=6 {
                fs::write(&reads, "call\n".repeat(read)).assert_value();
                let expected = match (mode, read + 1) {
                    ("withdrawn", 1..=2) => "predecessor",
                    ("withdrawn", _) => "ready",
                    (_, 1..=4) => "conflicting-predecessor",
                    _ => "conflict",
                };
                assert_response(&repo, "query", expected);
                assert_eq!(
                    fs::read_to_string(&reads).assert_value().lines().count(),
                    read + 1
                );
            }
        }
    }
}

#[test]
fn failed_counts_stop_the_queue_fixture() {
    for (fail_at, query) in [(1, "query"), (2, "query"), (2, "query QueueOutcome(")] {
        let repo = TempRepo::delivery();
        fixture(&repo, "missing");
        let program = repo.root.path().join("gh-queue-driver");
        let source = fs::read_to_string(&program).assert_value();
        write_executable(
            repo.root.path(),
            "wc",
            "#!/bin/sh\nset -eu\nif [ -f \"$HOME/wc-counted\" ]; then exit 23; fi\n: > \"$HOME/wc-counted\"\nexec /usr/bin/wc \"$@\"\n",
        );
        write_executable(
            repo.root.path(),
            "gh-queue-driver",
            &source.replace("/usr/bin/wc", "\"$HOME/wc\""),
        );
        fs::write(repo.root.path().join("enqueues"), "call\n").assert_value();
        fs::write(repo.root.path().join("queue-reads"), "call\n".repeat(3)).assert_value();
        if fail_at == 1 {
            fs::write(repo.root.path().join("wc-counted"), "").assert_value();
        }
        let result = output(&repo, query);
        assert_eq!(result.status.code(), Some(23), "{fail_at}: {query}");
        assert!(result.stdout.is_empty());
        assert_eq!(enqueues(&repo), 1);
    }
}
