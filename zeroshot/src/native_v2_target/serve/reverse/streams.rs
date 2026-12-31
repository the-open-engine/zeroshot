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

pub(super) struct Streams {
    target: Arc<NativeV2TargetAuthority>,
    staging: Option<WorkspaceFiles>,
    incoming: HashMap<u32, mpsc::Sender<Vec<u8>>>,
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
                if let Some(sender) = self.incoming.get(&id) {
                    // Bound buffering without dropping bytes from a slow reader.
                    let _ = sender.send(payload.to_vec()).await;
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

    async fn open(&mut self, id: u32, origin: &str) -> Result<(), ()> {
        validate_relay_origin(origin).map_err(|_| ())?;
        while self.tasks.try_join_next().is_some() {}
        self.incoming.retain(|_, sender| !sender.is_closed());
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
        let (sender, incoming) = mpsc::channel(16);
        self.incoming.insert(id, sender);
        let outgoing = self.outgoing.clone();
        self.tasks.spawn(async move {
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
            if write.write_all(&bytes).await.is_err() {
                break;
            }
        }
    };
    tokio::select! { () = send => {}, () = receive => {} }
}
