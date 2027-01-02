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
    Submit(Box<TargetRunRequest>),
    Resume {
        params: Box<RunResumeParams>,
        previous: RunId,
        successor: RunId,
        proxy: Option<UpstreamProxy>,
    },
    Observe {
        id: RunId,
        after: u64,
    },
    Force(RunForceParams),
    Steer(RunSteerParams),
    Ready,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Observation {
    pub page: serde_json::Value,
    pub recoverable: bool,
    pub checkpoints: crate::native_v2_supervisor::checkpoints::CheckpointIndex,
}

#[derive(Serialize, Deserialize)]
pub(super) enum Reply {
    Accepted,
    Missing,
    Page(Observation),
    Forced(Box<RunForceResult>),
    Steered(Box<RunSteerResult>),
}

struct Worker {
    target: Arc<NativeV2TargetAuthority>,
    storage: PathBuf,
    ledger: SqliteRunLedger,
    key: TargetBootstrapKey,
}

impl Worker {
    async fn apply(&self, op: Command) -> Result<Reply, String> {
        let controller = self.target.controller().await.map_err(|e| e.to_string())?;
        match op {
            Command::Ready => (),
            Command::Submit(request) => {
                self.target
                    .submit(*request)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Command::Resume {
                mut params,
                previous,
                successor,
                proxy,
            } => {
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
                if let Err(error) = controller.resume_public(*params).await {
                    remote_proxy::finish(&successor);
                    return Err(error.to_string());
                }
            }
            Command::Observe { id, after } => {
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
                let checkpoints = crate::native_v2_supervisor::checkpoints::export_index(
                    &crate::native_v2_hosting::worker_index(&self.storage, &id),
                )
                .map_err(|_| "checkpoint catalog unavailable")?;
                return Ok(Reply::Page(Observation {
                    page,
                    recoverable: status.workspace_recovery.recoverable,
                    checkpoints,
                }));
            }
            Command::Force(params) => {
                return controller
                    .force(params)
                    .await
                    .map(|v| Reply::Forced(Box::new(v)))
                    .map_err(|e| e.to_string());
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
mod tests {
    use super::*;
    use openengine_cluster_testkit::assertions::AssertValue;

    #[tokio::test]
    async fn each_direction_requires_the_expected_attempt_and_fresh_call() {
        let key = random().assert_value();
        let challenge = random().assert_value();
        let mut command = Vec::new();
        let sent = write(
            &mut command,
            &key,
            Frame::command(challenge),
            &Command::Ready,
        )
        .await
        .assert_value();
        let (op, received) =
            read::<Command>(&mut command.as_slice(), &key, Frame::command(challenge))
                .await
                .assert_value();
        assert!(matches!(op, Command::Ready));
        assert_eq!(sent, received);
        let stale = Frame::command(random().assert_value());
        assert!(
            read::<Command>(&mut command.as_slice(), &key, stale)
                .await
                .is_err()
        );
        let mut reply = Vec::new();
        write(
            &mut reply,
            &key,
            Frame::reply(challenge, received),
            &Reply::Accepted,
        )
        .await
        .assert_value();
        let (answer, _) = read::<Reply>(&mut reply.as_slice(), &key, Frame::reply(challenge, sent))
            .await
            .assert_value();
        assert!(matches!(answer, Reply::Accepted));
        let another = write(
            &mut Vec::new(),
            &key,
            Frame::command(challenge),
            &Command::Ready,
        )
        .await
        .assert_value();
        for frame in [Frame::command(challenge), Frame::reply(challenge, another)] {
            assert!(
                read::<Reply>(&mut reply.as_slice(), &key, frame)
                    .await
                    .is_err()
            );
        }
        let wrong_key = random().assert_value();
        assert!(
            read::<Reply>(
                &mut reply.as_slice(),
                &wrong_key,
                Frame::reply(challenge, sent)
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn rejects_invalid_lengths_before_reading_a_body() {
        for n in [0_u32, 8 * 1024 * 1024 + 1, u32::MAX] {
            let bytes = n.to_be_bytes();
            let result =
                read::<Command>(&mut bytes.as_slice(), &[0; 32], Frame::command([0; 32])).await;
            assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidData));
        }
    }
}
