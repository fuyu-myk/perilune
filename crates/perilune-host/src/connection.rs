use std::time::Duration;

use perilune_proto::{
    ClientMessage, HostMessage, MAGIC, PROTOCOL_VERSION, decode_client, read_frame_async,
    read_payload_async, write_frame_async,
};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};

use crate::session::Event;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const OUTBOX_CAPACITY: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnId(u64);

impl ConnId {
    #[cfg(test)]
    pub fn new(number: u64) -> Self {
        Self(number)
    }

    /// Unique for the life of the host, so it names a viewer to its owner.
    pub fn number(self) -> u64 {
        self.0
    }
}

/// The session's handle on one connected client.
pub struct ClientHandle {
    pub outbox: mpsc::Sender<HostMessage>,
    pub flushed: oneshot::Receiver<()>,
}

pub async fn accept_loop(listener: UnixListener, events: mpsc::Sender<Event>) {
    let own_uid = rustix::process::geteuid().as_raw();
    let mut next = 0;
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(err) => {
                eprintln!("perilune-host: accept failed: {err}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        match stream.peer_cred() {
            Ok(cred) if cred.uid() == own_uid => {}
            Ok(cred) => {
                eprintln!(
                    "perilune-host: rejected a connection from uid {}",
                    cred.uid()
                );
                continue;
            }
            Err(err) => {
                eprintln!("perilune-host: rejected a connection without credentials: {err}");
                continue;
            }
        }
        next += 1;
        tokio::spawn(serve(ConnId(next), stream, events.clone()));
    }
}

async fn serve(conn: ConnId, stream: UnixStream, events: mpsc::Sender<Event>) {
    let (mut reader, mut writer) = stream.into_split();
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, read_frame_async(&mut reader)).await {
        Ok(Ok(Some(ClientMessage::Hello { magic, version }))) if magic == MAGIC => {
            if version != PROTOCOL_VERSION {
                let reply = HostMessage::Incompatible {
                    version: PROTOCOL_VERSION,
                };
                if let Err(err) = write_frame_async(&mut writer, &reply).await {
                    eprintln!("perilune-host: could not refuse an incompatible client: {err}");
                }
                return;
            }
        }
        _ => return,
    }

    let (outbox, mut outgoing) = mpsc::channel::<HostMessage>(OUTBOX_CAPACITY);
    let (flush_done, flushed) = oneshot::channel();
    let handle = ClientHandle { outbox, flushed };
    if events
        .send(Event::Connected { conn, handle })
        .await
        .is_err()
    {
        return;
    }

    let mut writer_task = tokio::spawn(async move {
        while let Some(message) = outgoing.recv().await {
            if write_frame_async(&mut writer, &message).await.is_err() {
                break;
            }
        }
        if let Err(err) = tokio::io::AsyncWriteExt::shutdown(&mut writer).await
            && err.kind() != std::io::ErrorKind::NotConnected
        {
            eprintln!("perilune-host: closing a client failed: {err}");
        }
        flush_done.send(()).ok();
    });

    // Once the session lets a client go, as when it is displaced or sent away, its
    // queue is flushed and nothing more it sends is read.
    let mut writing = true;
    loop {
        tokio::select! {
            read = read_payload_async(&mut reader) => {
                let Ok(Some(payload)) = read else { break };
                let Ok(message) = decode_client(&payload) else { break };
                if events.send(Event::Message { conn, message }).await.is_err() {
                    break;
                }
            }
            _ = &mut writer_task, if writing => {
                writing = false;
                break;
            }
        }
    }
    events.send(Event::Disconnected { conn }).await.ok();
    if writing {
        writer_task.await.ok();
    }
}
