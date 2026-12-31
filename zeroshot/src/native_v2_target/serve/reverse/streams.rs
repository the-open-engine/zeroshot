//! Multiplex byte streams. Only the authenticated relay can open a stream.
//! Its origin describes discovery responses, never an address to dial.
use std::{collections::HashMap, io, sync::Arc};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinSet,
};
use tokio_tungstenite::tungstenite::Message;

use crate::native_v2_files::WorkspaceFiles;
use crate::native_v2_target_authority::{NativeV2TargetAuthority, NativeV2TargetServer};
use super::super::{direct_identity, oecp_endpoint};
use super::super::super::endpoint::validate_relay_origin;

const PAYLOAD: usize = 64 * 1024;
pub(super) use crate::target_client::RUNNER_FRAME_BYTES as FRAME_BYTES;
use crate::target_client::DEFAULT_RUNNER_STREAMS;
const OPEN: u8 = 1;
const DATA: u8 = 2;
const CLOSE: u8 = 3;
const CREDIT: u8 = 4;
pub(super) const WINDOW: usize = 16;

struct Stream {
    sender: mpsc::Sender<Vec<u8>>,
    task: tokio::task::AbortHandle,
}

pub(super) struct Streams {
    target: Arc<NativeV2TargetAuthority>,
    staging: Option<WorkspaceFiles>,
    incoming: HashMap<u32, Stream>,
    outgoing: mpsc::Sender<Message>,
    tasks: JoinSet<()>,
}

fn frame(id: u32, tag: u8, bytes: &[u8]) -> Message {
    let mut frame = Vec::with_capacity(bytes.len() + 5);
    frame.extend_from_slice(&id.to_be_bytes());
    frame.push(tag);
    frame.extend_from_slice(bytes);
    Message::binary(frame)
}

impl Streams {
    pub(super) fn new(
        target: Arc<NativeV2TargetAuthority>,
        staging: Option<WorkspaceFiles>,
    ) -> (Self, mpsc::Receiver<Message>) {
        let (outgoing, receiver) = mpsc::channel(64);
        (
            Self {
                target,
                staging,
                outgoing,
                incoming: HashMap::new(),
                tasks: JoinSet::new(),
            },
            receiver,
        )
    }

    pub(super) async fn dispatch(&mut self, message: Message) -> Result<(), ()> {
        let bytes = match message {
            Message::Ping(bytes) => {
                return self
                    .outgoing
                    .send(Message::Pong(bytes))
                    .await
                    .map_err(|_| ());
            }
            Message::Pong(_) => return Ok(()),
            Message::Binary(bytes) if (5..=FRAME_BYTES).contains(&bytes.len()) => bytes,
            _ => return Err(()),
        };
        let id = u32::from_be_bytes(bytes[..4].try_into().map_err(|_| ())?);
        let payload = &bytes[5..];
        match bytes[4] {
            OPEN => {
                self.open(id, std::str::from_utf8(payload).map_err(|_| ())?)
                    .await
            }
            DATA => {
                if let Some(stream) = self.incoming.get(&id) {
                    // A conforming sender cannot overrun the window. Isolate a peer
                    // violating it without ever blocking the shared socket reader.
                    if matches!(
                        stream.sender.try_send(payload.to_vec()),
                        Err(mpsc::error::TrySendError::Full(_))
                    ) {
                        stream.task.abort();
                        self.incoming.remove(&id);
                        self.outgoing
                            .send(frame(id, CLOSE, &[]))
                            .await
                            .map_err(|_| ())?;
                    }
                }
                Ok(())
            }
            CLOSE if payload.is_empty() => {
                self.incoming.remove(&id);
                Ok(())
            }
            _ => Err(()),
        }
    }

    #[cfg(test)]
    pub(super) fn stall(&mut self, id: u32) -> mpsc::Receiver<Vec<u8>> {
        let (sender, receiver) = mpsc::channel(WINDOW);
        let task = self.tasks.spawn(std::future::pending());
        self.incoming.insert(id, Stream { sender, task });
        receiver
    }

    async fn open(&mut self, id: u32, origin: &str) -> Result<(), ()> {
        validate_relay_origin(origin).map_err(|_| ())?;
        while self.tasks.try_join_next().is_some() {}
        self.incoming.retain(|_, stream| !stream.sender.is_closed());
        if self.incoming.contains_key(&id) {
            return Err(());
        }
        if self.tasks.len() >= DEFAULT_RUNNER_STREAMS {
            return self
                .outgoing
                .send(frame(id, CLOSE, &[]))
                .await
                .map_err(|_| ());
        }
        let server = NativeV2TargetServer::new_registered(
            self.target.clone(),
            direct_identity(),
            oecp_endpoint(origin).map_err(|_| ())?,
            self.staging.as_ref(),
        )
        .map_err(|_| ())?;
        let (sender, incoming) = mpsc::channel(WINDOW);
        let outgoing = self.outgoing.clone();
        let task = self.tasks.spawn(async move {
            if let Ok((client, socket)) = socket_pair().await {
                tokio::join!(
                    async {
                        let _ = server.serve_connection(socket).await;
                    },
                    pump(id, client, incoming, &outgoing)
                );
            }
            let _ = outgoing.send(frame(id, CLOSE, &[])).await;
        });
        self.incoming.insert(id, Stream { sender, task });
        Ok(())
    }
}

// The native server peeks TCP headers to select HTTP or OECP. Pass it only a verified
// connection to ourselves. Drop the ephemeral listener before serving a single byte.
async fn socket_pair() -> io::Result<(TcpStream, TcpStream)> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let local = listener.local_addr()?;
    let (client, (server, peer)) = tokio::try_join!(TcpStream::connect(local), listener.accept())?;
    if client.local_addr()? != peer || client.peer_addr()? != server.local_addr()? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok((client, server))
}

async fn pump(
    id: u32,
    mut client: TcpStream,
    mut incoming: mpsc::Receiver<Vec<u8>>,
    outgoing: &mpsc::Sender<Message>,
) {
    let (mut read, mut write) = client.split();
    let send = async {
        let mut buffer = vec![0; PAYLOAD];
        while let Ok(len) = read.read(&mut buffer).await {
            if len == 0
                || outgoing
                    .send(frame(id, DATA, &buffer[..len]))
                    .await
                    .is_err()
            {
                break;
            }
        }
    };
    let receive = async {
        while let Some(bytes) = incoming.recv().await {
            if write.write_all(&bytes).await.is_err()
                || outgoing.send(frame(id, CREDIT, &[])).await.is_err()
            {
                break;
            }
        }
    };
    tokio::select! { () = send => {}, () = receive => {} }
}
