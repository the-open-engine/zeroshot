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

use crate::native_v2_cli::{NativeV2CliError as Error, TargetQueueCommand};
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
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Job {
    target: TargetRecord,
    request: TargetRunRequest,
    state: State,
}

impl Job {
    // Replay the very same credential-free request. The registered target may resolve
    // named requirements. Retrying never authorizes a read of this CLI user's secrets.
    fn replay(&self) -> Result<&TargetRunRequest, Error> {
        let request = &self.request;
        if matches!(self.target.access, TargetAccess::Direct)
            && request.github_token.is_none()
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
                "queueing requires a complete submission without forwarded secrets or staged files"
                    .into(),
            ))
        }
    }

    fn public(&self) -> serde_json::Value {
        serde_json::json!({
            "target": self.target.name,
            "runId": self.request.run_id,
            "state": self.state,
            "submissionKey": self.request.submission.submission_key,
        })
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
            .edit(|jobs| Ok(jobs.iter().any(|j| j.target.id == target.id)))
            .map_err(|_| super::TargetConnectorError::PendingQueue)?;
        if pending {
            return Err(super::TargetConnectorError::PendingQueue);
        }
    }
    Ok(())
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
                if existing.request.submission != job.request.submission {
                    return Err(Error::SubmissionConflict {
                        existing_run_id: existing.request.run_id.as_str().to_owned(),
                    });
                }
                return Ok(existing.request.run_id.clone());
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
            if matches!(jobs[index].state, State::Unconfirmed | State::Stopping) {
                jobs[index].state = State::Stopping;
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
            for job in jobs.iter().filter(|job| job.state != State::Blocked) {
                // Check pending stops in order, then allow at most one start per target.
                let batch = selected.entry(&job.target.id).or_default();
                if batch
                    .last()
                    .is_none_or(|last| last.state == State::Stopping)
                {
                    batch.push(job.clone());
                }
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
            match (current.state, outcome) {
                // A delayed start could still arrive. Keep checking its stop, but a
                // missing run need not block the next job from trying the target's slot.
                (State::Stopping, Outcome::Absent) => return Ok(true),
                (_, Outcome::Blocked) if job.state != State::Waiting => {
                    // Lost authority to contact the target cannot settle an earlier send.
                }
                (_, Outcome::Stopped) | (State::Stopping, Outcome::Wait | Outcome::Blocked) => {
                    jobs.remove(index);
                }
                (State::Stopping, _) => {}
                (_, Outcome::Accepted) => {
                    jobs.remove(index);
                }
                (_, Outcome::Blocked) => current.state = State::Blocked,
                (_, Outcome::Wait) => current.state = State::Waiting,
                (_, Outcome::Unknown | Outcome::Absent) => {}
            }
            Ok(false)
        })
    }
}

enum Outcome {
    Accepted,
    Wait,
    Unknown,
    Absent,
    Stopped,
    Blocked,
}

async fn deliver(queue: &Queue, job: &Job) -> Result<Outcome, Error> {
    let registry =
        FileTargetRegistry::new(default_target_registry_path().map_err(cli_target_error)?);
    if !matches!(job.target.access, TargetAccess::Direct)
        || registry.get(&job.target.name).ok().as_ref() != Some(&job.target)
    {
        return Ok(Outcome::Blocked);
    }
    let endpoint = TargetEndpoint::direct(&job.target.origin)?;
    let client = endpoint.client();
    let id = job.request.run_id.clone();
    if matches!(job.state, State::Unconfirmed | State::Stopping) {
        match client.status(RunStatusParams::new(id.clone())).await {
            Ok(_) if job.state == State::Stopping => {
                client.force(RunForceParams::new(id)).await?;
                return Ok(Outcome::Stopped);
            }
            Ok(_) => return Ok(Outcome::Accepted),
            Err(error) if error.is_run_not_found() => {
                if job.state == State::Stopping {
                    return Ok(Outcome::Absent);
                }
            }
            Err(_) => return Ok(Outcome::Unknown),
        }
    }
    let Ok(request) = job.replay() else {
        return Ok(Outcome::Blocked);
    };
    let sending = queue.send_lock(&job.target)?;
    FileExt::lock_shared(&sending)?;
    if !queue.begin_submit(job)? {
        return Ok(Outcome::Unknown);
    }
    match client.submit(request).await {
        Ok(_) => Ok(Outcome::Accepted),
        Err(error) if error.is_target_busy() => Ok(Outcome::Wait),
        Err(Error::TargetTransport { .. }) if job.state == State::Waiting => Ok(Outcome::Wait),
        Err(error) if error.is_run_rejected() => Ok(Outcome::Blocked),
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
            if !queue.edit(|jobs| Ok(jobs.iter().any(|job| job.state != State::Blocked)))?
                || owner.try_lock_exclusive().is_err()
            {
                return Ok(());
            }
            continue;
        }
        // One attempt per target per round. An unavailable host cannot block a live one.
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
        state,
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
            let pending =
                queue.edit(|jobs| Ok(jobs.iter().map(Job::public).collect::<Vec<_>>()))?;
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
