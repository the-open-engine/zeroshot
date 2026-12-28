use super::*;
use super::super::tests::fixtures::{direct_target, exact_run_request};
use openengine_cluster_testkit::assertions::AssertValue;

fn pending() -> Job {
    Job {
        target: direct_target("http://127.0.0.1:8080"),
        request: exact_run_request(),
        state: State::Waiting,
    }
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
    let dir = tempfile::tempdir().assert_value();
    let queue = Queue(dir.path().to_owned());
    let id = queue.enqueue(pending()).assert_value();
    let first = queue.claim().assert_value().pop().assert_value();
    assert_eq!(first.state, State::Waiting);
    let restarted = Queue(dir.path().to_owned());
    let uncertain = restarted.claim().assert_value().pop().assert_value();
    assert_eq!(uncertain.state, State::Unconfirmed);
    // A removed or changed registration does not prove the prior send was refused.
    restarted
        .settle(&uncertain, Outcome::Blocked)
        .assert_value();
    let stopping = restarted.cancel(id.as_str()).assert_value();
    assert_eq!(stopping["state"], "stopping");
    restarted.settle(&first, Outcome::Accepted).assert_value();
    let stop = restarted.claim().assert_value().pop().assert_value();
    assert_eq!(stop.state, State::Stopping);
    restarted.settle(&stop, Outcome::Stopped).assert_value();
    assert!(queue.claim().assert_value().is_empty());
}
