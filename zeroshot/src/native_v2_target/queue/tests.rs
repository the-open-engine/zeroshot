use super::*;
use super::super::tests::fixtures::{direct_target, exact_run_request};
use openengine_cluster_testkit::assertions::AssertValue;

fn pending() -> Job {
    Job {
        target: direct_target("http://127.0.0.1:8080"),
        request: exact_run_request(),
        state: State::Waiting,
        credentials: None,
        accepted: None,
        blocked: None,
    }
}

fn pending_queue() -> (tempfile::TempDir, Queue, RunId) {
    let dir = tempfile::tempdir().assert_value();
    let queue = Queue(dir.path().to_owned());
    let id = queue.enqueue(pending()).assert_value();
    (dir, queue, id)
}

fn claim_one(queue: &Queue) -> Job {
    let mut batch = queue.claim().assert_value().pop().assert_value();
    assert_eq!(batch.len(), 1);
    batch.pop().assert_value()
}

#[test]
fn registered_queue_never_persists_credentials_or_duplicate_submissions() {
    let dir = tempfile::tempdir().assert_value();
    let queue = Queue(dir.path().to_owned());
    let mut job = pending();
    job.request.github_token = Some("private".to_owned());
    assert!(job.replay().is_err());
    assert!(queue.enqueue(job.clone()).is_err());
    let mut staged = pending();
    staged.request.submission.graph.initial_input =
        openengine_cluster_protocol::PayloadType::Filepath;
    staged.request.submission.initial_input = serde_json::json!({"fileId":"staged"});
    assert!(queue.enqueue(staged).is_err());
    assert!(!dir.path().join("submissions.json").exists());
    job.request.github_token = None;
    // Retry cannot inject any credential absent from the original online request.
    assert!(std::ptr::eq(job.replay().assert_value(), &job.request));
    let id = queue.enqueue(job.clone()).assert_value();
    job.request.run_id = RunId::new(uuid::Uuid::now_v7().to_string());
    assert_eq!(queue.enqueue(job).assert_value(), id);
    assert_eq!(queue.edit(|jobs| Ok(jobs.len())).assert_value(), 1);
    #[cfg(unix)]
    {
        let path = dir.path().join("submissions.json");
        let metadata = std::fs::metadata(path).assert_value();
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(
        queue.cancel(id.as_str()).assert_value()["state"],
        "cancelled"
    );
    assert!(queue.claim().assert_value().is_empty());
}

#[test]
fn registered_queue_cancellation_supersedes_an_unknown_start_on_restart() {
    let (dir, queue, id) = pending_queue();
    let first = claim_one(&queue);
    assert_eq!(first.state, State::Waiting);
    assert!(queue.begin_submit(&first).assert_value());
    let restarted = Queue(dir.path().to_owned());
    let uncertain = claim_one(&restarted);
    assert_eq!(uncertain.state, State::Unconfirmed);
    // A removed or changed registration does not prove the prior send was refused.
    restarted
        .settle(&uncertain, Outcome::Blocked(Block::Registration))
        .assert_value();
    let stopping = restarted.cancel(id.as_str()).assert_value();
    assert_eq!(stopping["state"], "stopping");
    restarted
        .settle(&first, Outcome::Accepted(id.clone()))
        .assert_value();
    assert!(!restarted.begin_submit(&uncertain).assert_value());
    let stop = claim_one(&restarted);
    assert_eq!(stop.state, State::Stopping);
    restarted.settle(&stop, Outcome::Stopped).assert_value();
    assert!(queue.claim().assert_value().is_empty());
}

#[test]
fn registered_queue_crash_after_claim_allows_local_cancellation() {
    let (dir, queue, id) = pending_queue();
    let claimed = claim_one(&queue);
    let restarted = Queue(dir.path().to_owned());
    assert_eq!(
        restarted.cancel(id.as_str()).assert_value()["state"],
        "cancelled"
    );
    assert!(!queue.begin_submit(&claimed).assert_value());
    assert!(restarted.claim().assert_value().is_empty());
}

#[test]
fn registered_queue_missing_stop_checks_for_late_acceptance_without_blocking_fifo() {
    let (dir, queue, id) = pending_queue();
    assert!(queue.begin_submit(&claim_one(&queue)).assert_value());
    let restarted = Queue(dir.path().to_owned());
    assert_eq!(
        restarted.cancel(id.as_str()).assert_value()["state"],
        "stopping"
    );
    for key in ["second", "third"] {
        let mut job = pending();
        job.request.run_id = RunId::new(uuid::Uuid::now_v7().to_string());
        job.request.submission.submission_key =
            openengine_cluster_protocol::IdempotencyKey::new(key).assert_value();
        restarted.enqueue(job).assert_value();
    }

    let batch = restarted.claim().assert_value().pop().assert_value();
    assert_eq!(batch.len(), 3);
    let (stop, next) = (&batch[0], &batch[1]);
    assert_eq!(stop.state, State::Stopping);
    assert!(!restarted.settle(stop, Outcome::Unknown).assert_value());
    assert!(restarted.settle(stop, Outcome::Absent).assert_value());
    assert!(!restarted.begin_submit(stop).assert_value());
    assert_eq!(next.request.submission.submission_key.as_str(), "second");
    assert!(restarted.begin_submit(next).assert_value());
    assert!(!restarted.settle(next, Outcome::Wait).assert_value());

    // If the delayed start won the slot, check it again before retrying the busy job.
    let batch = restarted.claim().assert_value().pop().assert_value();
    assert_eq!(batch[0].request.run_id, id);
    assert_eq!(batch[0].state, State::Stopping);
    assert_eq!(batch[1].request.run_id, next.request.run_id);
    assert_eq!(batch[1].state, State::Waiting);
    assert!(restarted.settle(&batch[0], Outcome::Stopped).assert_value());
    let batch = restarted.claim().assert_value().pop().assert_value();
    assert_eq!(batch[0].request.run_id, next.request.run_id);
}

#[test]
fn unconfirmed_queue_removal_requires_stopping_and_no_live_send() {
    let dir = tempfile::tempdir().assert_value();
    let registry = dir.path().join("targets.json");
    let path = dir.path().join("queue");
    std::fs::create_dir(&path).assert_value();
    let queue = Queue(path);
    let id = queue.enqueue(pending()).assert_value();
    let job = claim_one(&queue);
    assert!(check_removal(&registry, &job.target).is_err());
    assert!(queue.begin_submit(&job).assert_value());
    assert!(queue.confirm_stopped(id.as_str()).is_err());
    queue.cancel(id.as_str()).assert_value();
    let stopped = claim_one(&queue);
    queue
        .settle(&stopped, Outcome::Blocked(Block::Registration))
        .assert_value();
    assert!(check_removal(&registry, &job.target).is_err());
    let sending = queue.send_lock(&job.target).assert_value();
    FileExt::lock_shared(&sending).assert_value();
    assert!(queue.confirm_stopped(id.as_str()).is_err());
    drop(sending);
    let mut other = job.target.clone();
    other.id = uuid::Uuid::now_v7().to_string();
    let other_send = queue.send_lock(&other).assert_value();
    FileExt::lock_shared(&other_send).assert_value();
    queue.confirm_stopped(id.as_str()).assert_value();
    assert!(!queue.begin_submit(&job).assert_value());
    check_removal(&registry, &job.target).assert_value();
    assert!(queue.claim().assert_value().is_empty());
}

#[test]
fn queue_append_requires_the_original_registration() {
    let dir = tempfile::tempdir().assert_value();
    let registry = FileTargetRegistry::new(dir.path().join("targets.json"));
    let mut target = pending().target;
    assert!(registry.lock_registration(&target).is_err());
    registry.insert(target.clone()).assert_value();
    drop(registry.lock_registration(&target).assert_value());
    target.id = uuid::Uuid::now_v7().to_string();
    assert!(registry.lock_registration(&target).is_err());
}

#[test]
fn busy_and_credential_loss_cannot_clear_an_unconfirmed_send() {
    let (_dir, queue, id) = pending_queue();
    assert!(queue.begin_submit(&claim_one(&queue)).assert_value());
    let uncertain = claim_one(&queue);
    queue.settle(&uncertain, Outcome::Wait).assert_value();
    assert_eq!(claim_one(&queue).state, State::Unconfirmed);
    queue
        .settle(&uncertain, Outcome::Blocked(Block::Credentials))
        .assert_value();
    assert!(queue.claim().assert_value().is_empty());
    assert_eq!(
        queue.cancel(id.as_str()).assert_value()["state"],
        "stopping"
    );
    assert_eq!(claim_one(&queue).state, State::Stopping);
}

#[test]
fn cancellation_keeps_the_canonical_receipt_when_it_races_replay() {
    let (_dir, queue, id) = pending_queue();
    let first = claim_one(&queue);
    assert!(queue.begin_submit(&first).assert_value());
    assert_eq!(
        queue.cancel(id.as_str()).assert_value()["state"],
        "stopping"
    );
    let admitted = RunId::new(uuid::Uuid::now_v7().to_string());
    queue
        .settle(&first, Outcome::Accepted(admitted.clone()))
        .assert_value();
    let stop = claim_one(&queue);
    assert_eq!(stop.state, State::Stopping);
    assert_eq!(stop.public()["acceptedRunId"], admitted.as_str());
    assert!(!queue.begin_submit(&stop).assert_value());
}

#[test]
fn only_explicit_remote_conflicts_release_the_queue() {
    let conflict = |code: &str, status: u16| Error::Remote {
        code: code.into(),
        message: String::new(),
        details: Some(serde_json::json!({"httpStatus":status})),
    };
    assert!(!conflict("request_conflict", 409).is_run_rejected());
    assert!(!conflict("target.busy", 409).is_run_rejected());
    assert!(!conflict("request.conflict", 502).is_run_rejected());
    assert!(conflict("request.conflict", 409).is_run_rejected());
}
