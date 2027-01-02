//! Persistent, CLI-owned retry of an exact submission to one direct registration.
//! Never serialize invocation secrets or switch an outstanding job to a new registration.
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Write},
    path::PathBuf,
    process::Stdio,
    time::Duration,
};

use fs2::FileExt;
use futures_util::{StreamExt, TryStreamExt};
use openengine_cluster_protocol::{RunForceParams, RunId, RunStatusParams, TargetRunRequest};
use serde::{Deserialize, Serialize};

use crate::native_v2_cli::{DirectCredentials, NativeV2CliError as Error, TargetQueueCommand};
use super::{
    FileTargetRegistry, TargetAccess, TargetEndpoint, TargetRecord, TargetRegistry,
    cli_target_error, default_target_registry_path, registry,
};

const MAX_QUEUE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum State {
    Waiting,
    Unconfirmed,
    Stopping,
    Blocked,
    Accepted,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Block {
    Registration,
    Credentials,
    Rejected,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Job {
    target: TargetRecord,
    request: TargetRunRequest,
    state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credentials: Option<DirectCredentials>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blocked: Option<Block>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accepted: Option<RunId>,
}

impl Job {
    // Only the secret-free envelope and the original selection can cross the durable boundary.
    // Older entries have no grant and must never acquire one on replay.
    fn replay(&self) -> Result<&TargetRunRequest, Error> {
        let request = &self.request;
        if matches!(self.target.access, TargetAccess::Direct)
            && self
                .credentials
                .as_ref()
                .is_none_or(|plan| plan.registration_id() == self.target.id)
            && request.github_token.is_none()
            && !request.github_token_checkout_only
            && request.checkout_connection.is_none()
            && request.connections.is_empty()
            && request.git_credentials.is_none()
            && request.connection_resolver.is_none()
            && request.upstream_proxy.is_none()
            && request.requests.is_none()
            && !crate::native_v2_files::inputs::has_file_inputs(
                &request.submission.graph.initial_input,
                &request.submission.initial_input,
            )
            && request
                .submission
                .workspace
                .as_ref()
                .is_none_or(|w| w.seeds.is_empty())
        {
            Ok(request)
        } else {
            Err(Error::Usage(
                "queueing requires a complete submission without forwarded secrets or staged files. Save connections with zeroshot connection set and omit shell credentials"
                    .into(),
            ))
        }
    }

    fn ready(&self) -> bool {
        matches!(self.state, State::Stopping)
            || (matches!(self.state, State::Waiting | State::Unconfirmed) && self.blocked.is_none())
    }

    fn public(&self) -> serde_json::Value {
        let mut record = serde_json::json!({
            "target": self.target.name,
            "runId": self.request.run_id,
            "state": self.state,
            "submissionKey": self.request.submission.submission_key,
        });
        if let Some(block) = self.blocked {
            record["reason"] = match block {
                Block::Credentials => "restore the original connection or target capabilities, then run target queue list",
                Block::Registration => "original target registration unavailable",
                Block::Rejected => "submission rejected by target",
            }.into();
        }
        if let Some(id) = &self.accepted {
            record["acceptedRunId"] = id.as_str().into();
        }
        record
    }

    fn matches(
        &self,
        request: &TargetRunRequest,
        credentials: Option<&DirectCredentials>,
    ) -> Result<RunId, Error> {
        if self.request.submission != request.submission
            || self.credentials.as_ref() != credentials
            || !request.connections.is_empty()
            || request.github_token.is_some()
            || request.git_credentials.is_some()
        {
            return Err(Error::SubmissionConflict {
                existing_run_id: self.request.run_id.as_str().to_owned(),
            });
        }
        Ok(self
            .accepted
            .clone()
            .unwrap_or_else(|| self.request.run_id.clone()))
    }
}

struct Queue(PathBuf);

// Caller holds the registry lock. A queued retry must retain its original identity.
pub(super) fn check_removal(
    path: &std::path::Path,
    target: &TargetRecord,
) -> Result<(), super::TargetConnectorError> {
    let queue = Queue(path.with_file_name("queue"));
    if matches!(target.access, TargetAccess::Direct)
        && queue
            .0
            .try_exists()
            .map_err(super::TargetConnectorError::RegistryIo)?
    {
        let pending = queue
            .edit(|jobs| {
                Ok(jobs
                    .iter()
                    .any(|j| j.target.id == target.id && j.state != State::Accepted))
            })
            .map_err(|_| super::TargetConnectorError::PendingQueue)?;
        if pending {
            return Err(super::TargetConnectorError::PendingQueue);
        }
    }
    Ok(())
}

/// Serialize foreground retries of the same key across CLI processes. Lock striping bounds
/// the number of lock files without holding a queue or registry lock across the network.
pub(super) async fn submission_turn(
    target: &TargetRecord,
    request: &TargetRunRequest,
    credentials: Option<&DirectCredentials>,
) -> Result<File, Error> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    (
        target.id.as_str(),
        request.submission.submission_key.as_str(),
    )
        .hash(&mut hash);
    let queue = Queue::open()?;
    let file = queue.lock(&format!("submit-{:02x}.lock", hash.finish() % 256))?;
    let file = tokio::task::spawn_blocking(move || file.lock_exclusive().map(|()| file))
        .await
        .map_err(|_| Error::Local("submission lock unavailable".into()))??;
    queue.edit(|jobs| {
        if let Some(job) = jobs.iter().find(|job| {
            job.target.id == target.id
                && job.request.submission.submission_key == request.submission.submission_key
                && job.state != State::Accepted
        }) {
            return Err(Error::QueuedLocally {
                run_id: job.matches(request, credentials)?,
            });
        }
        Ok(file)
    })
}

impl Queue {
    fn open() -> Result<Self, Error> {
        let path = default_target_registry_path()
            .map_err(cli_target_error)?
            .with_file_name("queue");
        registry::create_private_directory(&path).map_err(cli_target_error)?;
        Ok(Self(path))
    }

    fn lock(&self, name: &str) -> Result<File, Error> {
        registry::open_lock(&self.0.join(name)).map_err(cli_target_error)
    }

    fn edit<T>(&self, action: impl FnOnce(&mut Vec<Job>) -> Result<T, Error>) -> Result<T, Error> {
        let lock = self.lock("queue.lock")?;
        lock.lock_exclusive()?;
        let path = self.0.join("submissions.json");
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_QUEUE_BYTES as u64) {
            return Err(Error::Local(
                "local target queue exceeds its size limit".into(),
            ));
        }
        let stored = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => b"[]".to_vec(),
            Err(error) => return Err(error.into()),
        };
        let mut jobs = serde_json::from_slice(&stored)?;
        let result = action(&mut jobs)?;
        let bytes = serde_json::to_vec(&jobs)?;
        if bytes.len() > MAX_QUEUE_BYTES {
            return Err(Error::Local("local target queue is full".into()));
        }
        if stored != bytes {
            registry::write_private_file(&path, &bytes).map_err(cli_target_error)?;
            #[cfg(unix)]
            File::open(&self.0)?.sync_all()?;
        }
        Ok(result)
    }

    fn enqueue(&self, job: Job) -> Result<RunId, Error> {
        job.replay()?;
        self.edit(|jobs| {
            if let Some(existing) = jobs.iter().find(|entry| {
                entry.target.id == job.target.id
                    && entry.request.submission.submission_key
                        == job.request.submission.submission_key
            }) {
                return existing.matches(&job.request, job.credentials.as_ref());
            }
            let id = job.request.run_id.clone();
            jobs.push(job);
            Ok(id)
        })
    }

    fn cancel(&self, id: &str) -> Result<serde_json::Value, Error> {
        self.edit(|jobs| {
            let index = jobs
                .iter()
                .position(|job| job.request.run_id.as_str() == id)
                .ok_or_else(|| Error::RunNotFound { run_id: id.into() })?;
            if jobs[index].state == State::Accepted {
                return Err(Error::Usage(
                    "submission already accepted, use the accepted run ID".into(),
                ));
            }
            if matches!(jobs[index].state, State::Unconfirmed | State::Stopping) {
                jobs[index].state = State::Stopping;
                jobs[index].blocked = None;
                return Ok(jobs[index].public());
            }
            jobs.remove(index);
            Ok(serde_json::json!({"runId":id,"state":"cancelled"}))
        })
    }

    fn send_lock(&self, target: &TargetRecord) -> Result<File, Error> {
        let id = uuid::Uuid::parse_str(&target.id)
            .map_err(|_| Error::Local("invalid queued target identity".into()))?;
        self.lock(&format!("sending-{id}.lock"))
    }

    fn confirm_stopped(&self, id: &str) -> Result<serde_json::Value, Error> {
        // A dispatcher that already armed a send may still be inside submit().
        // No new send can arm once cancel() has marked the job stopping.
        self.edit(|jobs| {
            let index = jobs
                .iter()
                .position(|j| j.request.run_id.as_str() == id)
                .ok_or_else(|| Error::RunNotFound { run_id: id.into() })?;
            if jobs[index].state != State::Stopping {
                return Err(Error::Usage(
                    "cancel the local submission before confirming it stopped".into(),
                ));
            }
        let sending = self.send_lock(&jobs[index].target)?;
        FileExt::try_lock_exclusive(&sending).map_err(|_| {
            Error::Usage(
                "a submission to this target is in progress. Verify the attempt again before retrying"
                    .into(),
            )
        })?;
            jobs.remove(index);
            Ok(serde_json::json!({"runId":id,"state":"cancelled"}))
        })
    }

    fn claim(&self) -> Result<Vec<Vec<Job>>, Error> {
        self.edit(|jobs| {
            let mut selected = BTreeMap::<_, Vec<Job>>::new();
            for job in jobs.iter().filter(|job| job.ready()) {
                // A confirmed start frees the dispatcher to fill the next slot immediately.
                selected
                    .entry(&job.target.id)
                    .or_default()
                    .push(job.clone());
            }
            Ok(selected.into_values().collect())
        })
    }

    // A crash while selecting or preparing a job leaves it cancellable without a target.
    // Only the final check immediately before submission arms receipt recovery.
    fn begin_submit(&self, job: &Job) -> Result<bool, Error> {
        self.edit(|jobs| {
            let Some(entry) = jobs.iter_mut().find(|entry| {
                entry.target == job.target && entry.request.run_id == job.request.run_id
            }) else {
                return Ok(false);
            };
            if entry.state != job.state
                || !matches!(entry.state, State::Waiting | State::Unconfirmed)
            {
                return Ok(false);
            }
            entry.state = State::Unconfirmed;
            Ok(true)
        })
    }

    fn settle(&self, job: &Job, outcome: Outcome) -> Result<bool, Error> {
        self.edit(|jobs| {
            let Some(index) = jobs
                .iter()
                .position(|entry| entry.request.run_id == job.request.run_id)
            else {
                return Ok(false);
            };
            let current = &mut jobs[index];
            match outcome {
                Outcome::Accepted(id) => {
                    if id != current.request.run_id {
                        current.accepted = Some(id);
                        if current.state != State::Stopping {
                            // Surface a canonical receipt obtained from a prior keyed submission.
                            current.state = State::Accepted;
                        }
                    } else if current.state != State::Stopping {
                        jobs.remove(index);
                    }
                    return Ok(true);
                }
                Outcome::Stopped => {
                    jobs.remove(index);
                    return Ok(true);
                }
                Outcome::Absent => return Ok(true),
                Outcome::Wait | Outcome::Blocked(_) if job.state != State::Waiting => {
                    // A busy retry, missing secret or rejected replay cannot settle a prior send.
                    if let Outcome::Blocked(reason) = outcome {
                        current.blocked = Some(reason);
                        return Ok(current.state != State::Stopping);
                    }
                }
                Outcome::Wait | Outcome::Blocked(_) if current.state == State::Stopping => {
                    jobs.remove(index);
                }
                Outcome::Blocked(reason) => {
                    current.state = State::Blocked;
                    current.blocked = Some(reason);
                    return Ok(true);
                }
                Outcome::Wait => current.state = State::Waiting,
                Outcome::Unknown => {}
            }
            Ok(false)
        })
    }
}

enum Outcome {
    Accepted(RunId),
    Wait,
    Unknown,
    Absent,
    Stopped,
    Blocked(Block),
}

async fn reconcile(endpoint: &TargetEndpoint, job: &Job) -> Result<Option<Outcome>, Error> {
    let client = endpoint.client();
    let id = job.accepted.as_ref().unwrap_or(&job.request.run_id).clone();
    if matches!(job.state, State::Unconfirmed | State::Stopping) {
        match client.status(RunStatusParams::new(id.clone())).await {
            Ok(status) if status.run_id != id => return Ok(Some(Outcome::Unknown)),
            Ok(status) if job.state == State::Stopping => {
                if matches!(
                    status.status,
                    openengine_cluster_protocol::HostedRunStatus::Target(
                        openengine_cluster_protocol::RunStatus::Finished { .. }
                    )
                ) {
                    return Ok(Some(Outcome::Stopped));
                }
                client.force(RunForceParams::new(id)).await?;
                return Ok(Some(Outcome::Unknown));
            }
            Ok(_) => return Ok(Some(Outcome::Accepted(id))),
            Err(error) if error.is_run_not_found() => {
                if job.state == State::Stopping {
                    return Ok(Some(Outcome::Absent));
                }
            }
            Err(_) => return Ok(Some(Outcome::Unknown)),
        }
    }
    Ok(None)
}

async fn deliver(queue: &Queue, job: &Job) -> Result<Outcome, Error> {
    let registry =
        FileTargetRegistry::new(default_target_registry_path().map_err(cli_target_error)?);
    if !matches!(job.target.access, TargetAccess::Direct)
        || registry.get(&job.target.name).ok().as_ref() != Some(&job.target)
    {
        return Ok(Outcome::Blocked(Block::Registration));
    }
    let endpoint = TargetEndpoint::direct(&job.target.origin)?;
    if let Some(result) = reconcile(&endpoint, job).await? {
        return Ok(result);
    }
    let id = job.request.run_id.clone();
    let Ok(request) = job.replay() else {
        return Ok(Outcome::Blocked(Block::Rejected));
    };
    let authorization = registry
        .recovery_authorization_with_source(&job.target.id, &id)
        .ok();
    if authorization
        .as_ref()
        .and_then(|auth| auth.direct_credentials.as_ref())
        != job.credentials.as_ref()
    {
        return Ok(Outcome::Blocked(Block::Credentials));
    }
    let post = match endpoint
        .prepare_queued(request, job.credentials.as_ref())
        .await
    {
        Ok(post) => post,
        Err(Error::TargetTransport { .. }) => return Ok(Outcome::Wait),
        Err(_) => return Ok(Outcome::Blocked(Block::Credentials)),
    };
    let sending = queue.send_lock(&job.target)?;
    FileExt::lock_shared(&sending)?;
    if !queue.begin_submit(job)? {
        return Ok(Outcome::Unknown);
    }
    let result = match post.send().await {
        Err(error) if error.is_unconfirmed_submission() => return Ok(Outcome::Unknown),
        result => result.map_err(|error| error.into_cli(&job.target)),
    };
    match result {
        Ok(receipt) => {
            if receipt.run_id != id
                && let Some(auth) = authorization
            {
                registry
                    .record_recovery_authorization_with_source(
                        &job.target.id,
                        &receipt.run_id,
                        &auth,
                    )
                    .map_err(cli_target_error)?;
            }
            Ok(Outcome::Accepted(receipt.run_id))
        }
        Err(error) if error.is_target_busy() => Ok(Outcome::Wait),
        Err(Error::TargetTransport { .. }) => Ok(Outcome::Wait),
        Err(error) if error.is_run_rejected() => Ok(Outcome::Blocked(Block::Rejected)),
        Err(_) => Ok(Outcome::Unknown),
    }
}

async fn dispatch(queue: &Queue) -> Result<(), Error> {
    let owner = queue.lock("dispatcher.lock")?;
    if let Err(error) = owner.try_lock_exclusive() {
        if error.kind() == io::ErrorKind::WouldBlock {
            return Ok(());
        }
        return Err(error.into());
    }
    loop {
        let jobs = queue.claim()?;
        if jobs.is_empty() {
            // Release ownership before the final read so a concurrent enqueue cannot miss us.
            FileExt::unlock(&owner)?;
            if !queue.edit(|jobs| Ok(jobs.iter().any(Job::ready)))?
                || owner.try_lock_exclusive().is_err()
            {
                return Ok(());
            }
            continue;
        }
        // Drain each target in FIFO order up to its first busy or uncertain start.
        futures_util::stream::iter(jobs)
            .map(|batch| async move {
                for job in batch {
                    let outcome =
                        tokio::time::timeout(Duration::from_secs(60), deliver(queue, &job))
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .unwrap_or(Outcome::Unknown);
                    if !queue.settle(&job, outcome)? {
                        break;
                    }
                }
                Ok::<_, Error>(())
            })
            .buffer_unordered(8)
            .try_collect::<()>()
            .await?;
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

fn wake() -> Result<(), Error> {
    let mut command = tokio::process::Command::new(std::env::current_exe()?);
    command
        .args(["target", "queue", "dispatch"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_clear();
    for name in [
        "PATH",
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "SystemRoot",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "ZEROSHOT_CONFIG_DIR",
        "ZEROSHOT_STATE_DIR",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "NO_PROXY",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let _child = crate::execution::platform::spawn_controller(
        &mut command,
        crate::execution::platform::LocalControllerMode::Detached,
    )?;
    Ok(())
}

pub(super) fn after_failure(
    target: &TargetRecord,
    request: TargetRunRequest,
    credentials: Option<DirectCredentials>,
    error: Error,
) -> Error {
    let state = match error {
        Error::SubmissionOutcomeUnknown { .. } if target.allow_offline => State::Unconfirmed,
        Error::TargetTransport { .. } if target.allow_offline => State::Waiting,
        ref error if error.is_target_busy() => State::Waiting,
        _ => return error,
    };
    let job = Job {
        target: target.clone(),
        request,
        credentials,
        state,
        accepted: None,
        blocked: None,
    };
    if let Err(refusal) = job.replay() {
        return if state == State::Unconfirmed {
            error
        } else {
            refusal
        };
    }
    // The initial online request may have raced with removal or replacement.
    // Never strand its input under an identity we can no longer contact.
    let Ok(registration) = default_target_registry_path()
        .and_then(|path| FileTargetRegistry::new(path).lock_registration(target))
    else {
        return error;
    };
    let queued = Queue::open().and_then(|queue| queue.enqueue(job));
    drop(registration);
    match queued {
        Ok(run_id) => match wake() {
            Ok(()) => Error::QueuedLocally { run_id },
            Err(_) => Error::Local(format!(
                "run {} is queued. Run `zeroshot target queue list` to restart dispatch",
                run_id.as_str()
            )),
        },
        Err(_) if state == State::Unconfirmed => error,
        Err(failure) => failure,
    }
}

pub(crate) async fn execute(
    command: TargetQueueCommand,
    output: &mut impl Write,
) -> Result<(), Error> {
    let queue = Queue::open()?;
    let result = match command {
        TargetQueueCommand::List => {
            let pending = queue.edit(|jobs| {
                let records = jobs.iter().map(Job::public).collect::<Vec<_>>();
                jobs.retain(|job| job.state != State::Accepted);
                for job in jobs {
                    if job.blocked == Some(Block::Credentials) {
                        if job.state == State::Blocked {
                            job.state = State::Waiting;
                        }
                        job.blocked = None;
                    }
                }
                Ok(records)
            })?;
            if !pending.is_empty() {
                wake()?;
            }
            serde_json::Value::Array(pending)
        }
        TargetQueueCommand::Cancel {
            run_id,
            confirmed_stopped,
        } => {
            let result = if confirmed_stopped {
                queue.confirm_stopped(&run_id)?
            } else {
                queue.cancel(&run_id)?
            };
            if result["state"] == "stopping" {
                wake()?;
            }
            result
        }
        TargetQueueCommand::Dispatch => return dispatch(&queue).await,
    };
    writeln!(output, "{result}")?;
    Ok(())
}

#[cfg(test)]
#[path = "queue/tests.rs"]
mod tests;
