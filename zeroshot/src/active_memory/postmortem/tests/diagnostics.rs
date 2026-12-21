use super::*;

#[tokio::test]
async fn role_startup_and_unanswered_provider_failures_keep_the_cause_without_primary_evidence() {
    use crate::v2_run_ledger::SafeLogStream;
    for before_start in [true, false] {
        let fixture = fixture(Default::default(), Some(seed_lesson()), true).await;
        fixture
            .driver
            .fail_before_start
            .store(before_start, Ordering::SeqCst);
        fixture
            .driver
            .fail_without_answer
            .store(!before_start, Ordering::SeqCst);
        fixture.drive().await;
        let stored = fixture
            .ledger
            .snapshot_and_tail(&fixture.run_id, None)
            .await
            .assert_value();
        let errors: Vec<_> = stored
            .events
            .iter()
            .filter_map(|event| match &event.event {
                RunEvent::SafeLog {
                    stream: SafeLogStream::Error,
                    line,
                    diagnostic,
                    ..
                } => {
                    assert!(diagnostic.is_none());
                    Some(line.as_str())
                }
                _ => None,
            })
            .collect();
        let cause = if before_start {
            "native session initialization refused"
        } else {
            "provider stderr: model not available"
        };
        for role in super::super::plan::Role::ALL {
            assert!(
                errors
                    .iter()
                    .any(|line| line.contains(role.name()) && line.contains(cause)),
                "{errors:?}"
            );
        }
        assert_eq!(
            errors
                .iter()
                .filter(|line| line.contains("postmortem completed:"))
                .count(),
            1
        );
        assert!(stored.snapshot.failure_context.is_none());
    }
}

#[tokio::test]
async fn rejected_discovery_reports_the_gate_without_publishing_proposal_text() {
    for (field, replacement, diagnostic) in [
        ("node_id", json!("invented_node"), "unknown executed node"),
        (
            "references",
            json!(["node:worker", "repository:src/provider.rs"]),
            "observed main-run evidence for this node",
        ),
        (
            "references",
            json!(["hook:999", "repository:src/provider.rs"]),
            "invalid evidence references",
        ),
        (
            "identifiers",
            json!(["invented_identifier"]),
            "source does not verify",
        ),
        (
            "title",
            json!("private-proposal-marker".repeat(10)),
            "invalid lesson card: invalid active memory: title",
        ),
    ] {
        let fixture = fixture(Default::default(), None, true).await;
        fixture.substantial_exploration();
        let mut proposal = candidate("worker");
        // In the association case, the invented identifier must be the only association.
        if field == "identifiers" {
            proposal["files"] = json!([]);
            proposal["folders"] = json!([]);
        }
        proposal[field] = replacement;
        fixture.output("repository", json!({"lessons":[proposal]}));
        fixture.drive().await;
        assert!(fixture.lessons().await.is_empty());
        let tail = fixture
            .ledger
            .snapshot_and_tail(&fixture.run_id, None)
            .await
            .assert_value();
        let logs = tail
            .events
            .iter()
            .filter_map(|event| match &event.event {
                RunEvent::SafeLog { line, .. } => Some(line.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(logs.contains(diagnostic), "missing {diagnostic}: {logs}");
        assert!(!logs.contains("private-proposal-marker"));
        assert!(logs.contains("4 roles completed, 0 failed, 0 mutations published"));
    }
}

#[tokio::test]
async fn discovery_retains_valid_siblings_and_reports_each_rejection() {
    for role in ["graph", "repository"] {
        for ordering in ["valid", "first", "last", "multiple", "invalid"] {
            let fixture = fixture(Default::default(), None, true).await;
            fixture.substantial_exploration();
            let first = candidate("worker");
            let mut second = first.clone();
            second["recommendation"] = json!(
                "Check the cached provider environment before validating OAuth refresh tokens."
            );
            let mut long = first.clone();
            long["title"] = json!(format!("private-title-{}", "x".repeat(89)));
            assert_eq!(long["title"].as_str().assert_value().len(), 103);
            long["recommendation"] = json!("private rejected recommendation");
            let mut foreign = first.clone();
            foreign["node_id"] = json!("private-node-marker");
            foreign["recommendation"] = json!("private rejected foreign-node recommendation");
            let (lessons, rejected, accepted) = match ordering {
                "valid" => (vec![first, second], vec![], 2),
                "first" => (vec![long, first, second], vec![(1, "title")], 2),
                "last" => (vec![first, second, long], vec![(3, "title")], 2),
                "multiple" => (
                    vec![long, first, foreign, second],
                    vec![(1, "title"), (3, "unknown executed node")],
                    2,
                ),
                _ => (
                    vec![long, foreign],
                    vec![(1, "title"), (2, "unknown executed node")],
                    0,
                ),
            };
            fixture.output(role, json!({"lessons":lessons}));
            fixture.drive().await;
            let persisted = fixture.lessons().await;
            assert_eq!(persisted.len(), accepted, "{role}/{ordering}");
            assert!(
                persisted
                    .iter()
                    .all(|lesson| !lesson.title.contains("private"))
            );
            let stored = fixture
                .ledger
                .snapshot_and_tail(&fixture.run_id, None)
                .await
                .assert_value();
            let errors = stored
                .events
                .iter()
                .filter_map(|event| match &event.event {
                    RunEvent::SafeLog {
                        stream: crate::v2_run_ledger::SafeLogStream::Error,
                        line,
                        diagnostic,
                        ..
                    } => {
                        assert!(diagnostic.is_none());
                        Some(line.as_str())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                errors.len(),
                rejected.len(),
                "{role}/{ordering}: {errors:?}"
            );
            for (ordinal, reason) in rejected {
                assert!(
                    errors.iter().any(|line| line.contains(&format!(
                        "active_memory_{role} candidate {ordinal} rejected:"
                    )) && line.contains(reason)),
                    "{errors:?}"
                );
            }
            assert!(errors.iter().all(|line| !line.contains("private")));
            assert!(stored.snapshot.failure_context.is_none());
            assert_eq!(fixture.driver.globals.load(Ordering::SeqCst), 3);
            assert_eq!(fixture.driver.closed.load(Ordering::SeqCst), 4);
        }
    }
}

#[tokio::test]
async fn malformed_discovery_response_does_not_salvage_siblings() {
    for role in ["graph", "repository"] {
        let fixture = fixture(Default::default(), None, true).await;
        fixture.substantial_exploration();
        fixture.output(
            role,
            json!({"lessons":[candidate("worker"), {"title":"incomplete"}]}),
        );
        fixture.drive().await;
        assert!(fixture.lessons().await.is_empty());
        let stored = fixture
            .ledger
            .snapshot_and_tail(&fixture.run_id, None)
            .await
            .assert_value();
        // The runner may reject the response contract before proposal admission sees it.
        assert!(stored.events.iter().any(|event| matches!(&event.event, RunEvent::SafeLog {line, ..} if line.as_str().contains(&format!("Active Memory active_memory_{role} failed:")))));
        assert_eq!(fixture.driver.globals.load(Ordering::SeqCst), 3);
    }
}
