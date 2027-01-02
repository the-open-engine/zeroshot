//! Private attempt channel. Each connection serves one authenticated command.
//! Commands bind to the worker's fresh challenge. Replies also bind to the
//! coordinator's fresh request nonce, even when a peer repeats a challenge.
use std::{io, net::IpAddr, path::PathBuf, sync::Arc, time::Duration};

use openengine_cluster_protocol::*;
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use crate::{
    native_v2_hosting::remote_proxy,
    native_v2_target_authority::{NativeV2TargetAuthority, TargetBootstrapKey},
    v2_run_ledger::sqlite::SqliteRunLedger,
};

#[derive(Serialize, Deserialize)]
pub(super) enum Command {
    Publication(PublicationRead),
    Stage(super::publications::Stage),
    Submit(Box<TargetRunRequest>),
    Stamp {
        run_id: RunId,
        part: RunId,
        entry: String,
        entered_at: UnixTimestampMillis,
    },
    Activate {
        run_id: RunId,
        part: RunId,
    },
    Decide {
        run_id: RunId,
        part: RunId,
        decisions: Vec<RegisteredDecision>,
    },
    Resume {
        decisions: Option<Vec<RegisteredDecision>>,
        params: Box<RunResumeParams>,
        previous: RunId,
        successor: RunId,
        proxy: Option<UpstreamProxy>,
    },
    Observe {
        id: RunId,
        previous: Option<RunId>,
        after: u64,
    },
    Force(RunForceParams),
    Steer(RunSteerParams),
    Ready,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Observation {
    pub publications: Vec<PublicationKey>,
    pub page: serde_json::Value,
    pub recoverable: bool,
    pub checkpoints: crate::native_v2_supervisor::checkpoints::CheckpointIndex,
}

#[derive(Serialize, Deserialize)]
pub(super) enum Reply {
    Manifest(PublicationManifest),
    Chunk(Vec<u8>),
    Accepted,
    Missing,
    WorkspaceGone,
    Page(Observation),
    Steered(Box<RunSteerResult>),
}

struct Worker {
    target: Arc<NativeV2TargetAuthority>,
    storage: PathBuf,
    ledger: SqliteRunLedger,
    key: TargetBootstrapKey,
}

async fn workflow(
    controller: &crate::native_v2_platform::NativeV2PlatformController,
    command: RegisteredRecovery,
) -> Result<(), String> {
    match controller
        .registered_command(command)
        .await
        .map_err(|e| e.to_string())?
    {
        RegisteredRecoveryReply::Workflow(_) => Ok(()),
        _ => Err("invalid workflow command".into()),
    }
}

async fn resume(
    controller: &crate::native_v2_platform::NativeV2PlatformController,
    (previous, successor): (RunId, RunId),
    mut params: RunResumeParams,
    proxy: Option<UpstreamProxy>,
) -> Result<(), String> {
    let family = controller
        .run_lineage(&params.run_id)
        .await
        .map_err(|e| e.to_string())?;
    if family.current() != &previous || family.root() != &params.run_id {
        return Err("workspace owner changed".into());
    }
    params.run_id = previous.clone();
    params.part_id = previous;
    params.successor_run_id = successor.clone();
    let activate = proxy.as_ref().is_some_and(|p| p.cli.is_some());
    if let Some(scope) = proxy {
        let pending = remote_proxy::prepare(&successor, scope, None)
            .await
            .map_err(|()| "proxy unavailable")?;
        if let Some(proxy) = pending {
            proxy
                .activate(&successor)
                .map_err(|()| "proxy binding rejected")?;
        }
    }
    if activate {
        controller
            .registered
            .stage(&successor, None)
            .map_err(|e| e.to_string())?;
    }
    if let Err(error) = controller.resume_public(params).await {
        controller.registered.remove(&successor);
        remote_proxy::finish(&successor);
        return Err(error.to_string());
    }
    Ok(())
}

impl Worker {
    async fn apply(&self, op: Command) -> Result<Reply, String> {
        let controller = self.target.controller().await.map_err(|e| e.to_string())?;
        match op {
            Command::Ready => (),
            Command::Stage(upload) => {
                let root = self.storage.clone();
                return tokio::task::spawn_blocking(move || upload.accept(&root))
                    .await
                    .map_err(|_| "staging interrupted")?;
            }
            Command::Publication(read) => {
                let store = crate::native_v2_files::captures::CaptureStore::new(&self.storage);
                return tokio::task::spawn_blocking(move || {
                    let manifest = matches!(read, PublicationRead::Manifest { .. });
                    if matches!(read, PublicationRead::Imported { .. }) {
                        return Err("invalid worker read".into());
                    }
                    let bytes = store.respond(read).map_err(|_| "publication unavailable")?;
                    if manifest {
                        serde_json::from_slice(&bytes)
                            .map(Reply::Manifest)
                            .map_err(|_| "invalid publication".into())
                    } else {
                        Ok(Reply::Chunk(bytes))
                    }
                })
                .await
                .map_err(|_| "read interrupted")?;
            }
            Command::Submit(request) => {
                self.target
                    .submit(*request)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Command::Stamp {
                run_id,
                part,
                entry,
                entered_at,
            } => {
                workflow(
                    &controller,
                    RegisteredRecovery::Stamp {
                        run_id,
                        part,
                        entry,
                        entered_at,
                    },
                )
                .await?;
            }
            Command::Activate { run_id, part } => {
                workflow(&controller, RegisteredRecovery::Activate { run_id, part }).await?;
            }
            Command::Decide {
                run_id,
                part,
                decisions,
            } => {
                workflow(
                    &controller,
                    RegisteredRecovery::Decide {
                        run_id,
                        part,
                        decisions,
                    },
                )
                .await?;
            }
            Command::Resume {
                params,
                previous,
                successor,
                proxy,
                decisions: Some(decisions),
            } => {
                let reply = controller
                    .registered_command(RegisteredRecovery::Wake {
                        params,
                        previous,
                        successor,
                        upstream_proxy: proxy,
                        decisions,
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                match reply {
                    RegisteredRecoveryReply::Accepted { .. } => (),
                    RegisteredRecoveryReply::WorkspaceGone => return Ok(Reply::WorkspaceGone),
                    _ => return Err("invalid wake".into()),
                }
            }
            Command::Resume {
                decisions: None,
                params,
                previous,
                successor,
                proxy,
            } => {
                resume(&controller, (previous, successor), *params, proxy).await?;
            }
            Command::Observe {
                id,
                previous,
                after,
            } => {
                return self.observe(id, previous, after).await;
            }
            Command::Force(params) => {
                controller.force(params).await.map_err(|e| e.to_string())?;
            }
            Command::Steer(params) => {
                return controller
                    .steer(params)
                    .await
                    .map(|v| Reply::Steered(Box::new(v)))
                    .map_err(|e| e.to_string());
            }
        }
        Ok(Reply::Accepted)
    }

    async fn observe(
        &self,
        id: RunId,
        previous: Option<RunId>,
        after: u64,
    ) -> Result<Reply, String> {
        let controller = self.target.controller().await.map_err(|e| e.to_string())?;
        // A successor ledger can exist before the workspace rename commits.
        // Start at the previous owner so an orphan cannot publish itself.
        if let Some(previous) = previous {
            let family = controller
                .run_lineage(&previous)
                .await
                .map_err(|e| e.to_string())?;
            if family.current() != &id {
                return Ok(Reply::Missing);
            }
        }
        let Some(page) = self
            .ledger
            .export_page(&id, after)
            .await
            .map_err(|_| "ledger unavailable")?
        else {
            return Ok(Reply::Missing);
        };
        let status = controller
            .status(RunStatusParams::new(id.clone()))
            .await
            .map_err(|e| e.to_string())?;
        if matches!(status.status, RunStatus::Suspended { .. }) {
            controller.wait_runtime_settled(&id).await;
        }
        let recoverable = controller.retained_registered_workspace(&id).await;
        let checkpoints = crate::native_v2_supervisor::checkpoints::export_index(
            &crate::native_v2_hosting::worker_index(&self.storage, &id),
        )
        .map_err(|_| "checkpoint catalog unavailable")?;
        let store = crate::native_v2_files::captures::CaptureStore::new(&self.storage);
        let publications = tokio::task::spawn_blocking(move || store.pending(&id))
            .await
            .map_err(|_| "interrupted")?
            .map_err(|_| "publication unavailable")?;
        Ok(Reply::Page(Observation {
            publications,
            page,
            recoverable,
            checkpoints,
        }))
    }

    async fn serve(&self, mut stream: TcpStream) -> io::Result<()> {
        let challenge = random()?;
        stream.write_all(&challenge).await?;
        let (op, nonce) = tokio::time::timeout(
            Duration::from_secs(10),
            read(
                &mut stream,
                self.key.worker_key(),
                Frame::command(challenge),
            ),
        )
        .await??;
        let result = self.apply(op).await;
        write(
            &mut stream,
            self.key.worker_key(),
            Frame::reply(challenge, nonce),
            &result,
        )
        .await?;
        Ok(())
    }
}

pub(crate) async fn serve(
    listener: TcpListener,
    target: Arc<NativeV2TargetAuthority>,
    storage: PathBuf,
    key: TargetBootstrapKey,
) -> io::Result<()> {
    let ledger =
        SqliteRunLedger::open_read_only(storage.join("runs.sqlite3")).map_err(io::Error::other)?;
    let worker = Arc::new(Worker {
        target,
        ledger,
        storage,
        key,
    });
    let mut connections = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            result = listener.accept(), if connections.len() < 8 => {
                let (stream,_)=result?;
                let worker=worker.clone();
                connections.spawn(async move {let _=tokio::time::timeout(Duration::from_secs(180),worker.serve(stream)).await;});
            }
            _=connections.join_next(),if !connections.is_empty()=>{}
        }
    }
}

pub(super) async fn call(
    ip: IpAddr,
    key: &[u8; 32],
    request: &Command,
) -> io::Result<Result<Reply, String>> {
    let mut stream = TcpStream::connect((ip, 8080)).await?;
    let mut challenge = [0; 32];
    stream.read_exact(&mut challenge).await?;
    let nonce = write(&mut stream, key, Frame::command(challenge), request).await?;
    let (reply, _) = read(&mut stream, key, Frame::reply(challenge, nonce)).await?;
    Ok(reply)
}

pub(super) fn random() -> io::Result<[u8; 32]> {
    let mut v = [0; 32];
    SystemRandom::new().fill(&mut v).map_err(|_| invalid())?;
    Ok(v)
}

struct Frame {
    aad: Vec<u8>,
    limit: usize,
}

impl Frame {
    // An ordinary submission is at most 4 MiB. Allow for the private
    // envelope while limiting eight unauthenticated readers to 64 MiB.
    fn command(challenge: [u8; 32]) -> Self {
        Self {
            aad: challenge.to_vec(),
            limit: 8 * 1024 * 1024,
        }
    }

    fn reply(challenge: [u8; 32], request_nonce: [u8; 12]) -> Self {
        // Distinct AAD lengths separate commands from replies. A reply may
        // also include a replay page and a checkpoint catalog.
        let mut aad = challenge.to_vec();
        aad.extend_from_slice(&request_nonce);
        Self {
            aad,
            limit: 64 * 1024 * 1024,
        }
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid worker frame")
}

fn cipher(key: &[u8; 32]) -> io::Result<aead::LessSafeKey> {
    aead::UnboundKey::new(&aead::AES_256_GCM, key)
        .map(aead::LessSafeKey::new)
        .map_err(|_| invalid())
}

async fn write(
    stream: &mut (impl AsyncWrite + Unpin),
    key: &[u8; 32],
    frame: Frame,
    value: &impl Serialize,
) -> io::Result<[u8; 12]> {
    let mut bytes = serde_json::to_vec(value)?;
    let mut nonce = [0; 12];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| invalid())?;
    cipher(key)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(frame.aad),
            &mut bytes,
        )
        .map_err(|_| invalid())?;
    if bytes.len() > frame.limit {
        return Err(invalid());
    }
    stream.write_u32(bytes.len() as u32).await?;
    stream.write_all(&nonce).await?;
    stream.write_all(&bytes).await?;
    Ok(nonce)
}

async fn read<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
    key: &[u8; 32],
    frame: Frame,
) -> io::Result<(T, [u8; 12])> {
    let n = stream.read_u32().await? as usize;
    if n < aead::AES_256_GCM.tag_len() || n > frame.limit {
        return Err(invalid());
    }
    let mut nonce = [0; 12];
    stream.read_exact(&mut nonce).await?;
    let mut bytes = vec![0; n];
    stream.read_exact(&mut bytes).await?;
    let clear = cipher(key)?
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(frame.aad),
            &mut bytes,
        )
        .map_err(|_| invalid())?;
    let value = bounded_json_from_slice(clear).map_err(|_| invalid())?;
    Ok((value, nonce))
}

#[cfg(test)]
mod tests;
