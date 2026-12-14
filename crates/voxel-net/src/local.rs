//! Bounded wire-frame channels for an integrated session.

use super::*;
use std::sync::{Arc, OnceLock};
// Capacity-aware queues keep terrain bursts from starving control traffic.
use tokio::sync::mpsc::{Receiver, Sender, channel, error::TrySendError};
use voxel_protocol::{WireMessage, decode_frame, encode_frame};

enum Frame {
    // Local terrain shares immutable chunks. All other messages retain their wire semantics.
    Column(ChunkEpoch, ColumnData),
    Control(Vec<u8>),
    Stream(Vec<u8>),
    Datagram(bytes::Bytes),
}

struct End {
    tx: Sender<Frame>,
    rx: Receiver<Frame>,
    close: Arc<OnceLock<String>>,
}

impl End {
    /// Limits work per poll even if producers refill the queue.
    const POLL_BUDGET: usize = 256;

    /// Both directions reserve space before encoding. A failed encoder
    /// drops its permit and leaves the channel available for the next frame.
    fn control(&self, message: &impl WireMessage) -> Result<(), NetError> {
        if self.close.get().is_some() {
            return Err(NetError::Disconnected);
        }
        let permit = self.tx.try_reserve().map_err(|error| match error {
            TrySendError::Full(_) => NetError::Full,
            TrySendError::Closed(_) => NetError::Disconnected,
        })?;
        permit.send(Frame::Control(encode_frame(message)?));
        Ok(())
    }

    /// Enqueues an encoded frame without stalling either simulation.
    fn send(&self, frame: Frame) -> Result<(), NetError> {
        if self.close.get().is_some() {
            return Err(NetError::Disconnected);
        }
        self.tx.try_send(frame).map_err(|err| match err {
            TrySendError::Full(_) => NetError::Full,
            TrySendError::Closed(_) => NetError::Disconnected,
        })
    }

    /// Drains frames before reporting a close, even when the data queue was full.
    fn drain(
        &mut self,
        mut receive: impl FnMut(Frame) -> Result<(), NetError>,
    ) -> Option<String> {
        // Snapshot closure first so a concurrent final send is drained before its close.
        let reason = self.close.get().cloned();
        // Limit a single poll even when a producer refills slots as they are consumed.
        for _ in 0..Self::POLL_BUDGET {
            let Ok(frame) = self.rx.try_recv() else {
                return reason;
            };
            if let Err(err) = receive(frame) {
                let _ = self.close.set(err.to_string());
                return self.close.get().cloned();
            }
        }
        None
    }
}

impl Drop for End {
    /// Wakes the peer's lifecycle check when a handle is abandoned.
    fn drop(&mut self) {
        let _ = self.close.set("local peer dropped".into());
    }
}

/// Server half of an integrated session.
pub struct LocalServer {
    peer: Option<End>,
    announce: bool,
}

/// Client half of an integrated session.
pub struct LocalClient(Option<End>);

/// Creates a pair of bounded queues carrying the same frames as a remote peer.
pub fn local_pair(capacity: usize) -> (LocalServer, LocalClient) {
    // A nonblocking pair needs at least one slot to make progress.
    let (up, server) = channel(capacity.max(1));
    let (down, client) = channel(capacity.max(1));
    let close = Arc::new(OnceLock::new());
    (
        LocalServer {
            peer: Some(End {
                tx: down,
                rx: server,
                close: Arc::clone(&close),
            }),
            announce: true,
        },
        LocalClient(Some(End {
            tx: up,
            rx: client,
            close,
        })),
    )
}

impl LocalServer {
    /// Reserve queue capacity for actions even while the player is moving into new terrain.
    fn terrain_peer(&self, id: ConnectionId) -> Result<&End, NetError> {
        let peer = self.peer(id)?;
        let capacity = peer.tx.max_capacity();
        if capacity - peer.tx.capacity()
            >= capacity.min(End::POLL_BUDGET).div_ceil(2)
        {
            return Err(NetError::Full);
        }
        Ok(peer)
    }

    /// Resolves only the integrated connection ID.
    fn peer(&self, id: ConnectionId) -> Result<&End, NetError> {
        self.peer
            .as_ref()
            .filter(|_| id == LOCAL)
            .ok_or(NetError::Disconnected)
    }
}

impl NetServer for LocalServer {
    /// Permit shared snapshots only for the currently attached local receiver.
    fn shares_columns(&self, conn: ConnectionId) -> bool {
        self.peer(conn).is_ok()
    }

    /// Queue the same Arc-backed data that the server simulation reads.
    fn send_shared_column(
        &mut self,
        conn: ConnectionId,
        epoch: ChunkEpoch,
        column: ColumnData,
    ) -> Result<(), NetError> {
        self.terrain_peer(conn)?.send(Frame::Column(epoch, column))
    }
    /// Announces the peer before delivering its first frame.
    fn poll_events(&mut self, out: &mut Vec<ServerEvent>) {
        if std::mem::take(&mut self.announce) {
            out.push(ServerEvent::Connected(LOCAL));
        }
        if let Some(reason) = self.peer.as_mut().and_then(|peer| {
            peer.drain(|frame| {
                out.push(match frame {
                    Frame::Control(bytes) => ServerEvent::Control {
                        conn: LOCAL,
                        message: decode_frame(&bytes)?,
                    },
                    Frame::Datagram(bytes) => ServerEvent::Datagram {
                        conn: LOCAL,
                        message: decode_frame(&bytes)?,
                    },
                    Frame::Stream(_) | Frame::Column(..) => {
                        return Err(NetError::transport(
                            "unexpected client stream",
                        ));
                    },
                });
                Ok(())
            })
        }) {
            self.peer.take();
            out.push(ServerEvent::Disconnected {
                conn: LOCAL,
                reason,
            });
        }
    }
    /// Queues a server control frame.
    fn send_control(
        &mut self,
        conn: ConnectionId,
        message: ControlS2C,
    ) -> Result<(), NetError> {
        self.send_control_ref(conn, &message)
    }
    /// Reserve the bounded channel before encoding a grid or large inventory.
    fn send_control_ref(
        &mut self,
        conn: ConnectionId,
        message: &ControlS2C,
    ) -> Result<(), NetError> {
        self.peer(conn)?.control(message)
    }
    /// Queues an independently framed bulk transfer.
    fn send_stream_ref(
        &mut self,
        conn: ConnectionId,
        message: &StreamS2C,
    ) -> Result<(), NetError> {
        // Custom hosts may still supply already encoded terrain frames.
        let peer = if matches!(
            message,
            StreamS2C::ChunkSnapshot(_) | StreamS2C::Column(_)
        ) {
            self.terrain_peer(conn)?
        } else {
            self.peer(conn)?
        };
        peer.send(Frame::Stream(encode_frame(message)?))
    }
    /// Queues a bounded world update.
    fn send_encoded_datagram(
        &mut self,
        conn: ConnectionId,
        message: &EncodedDatagram,
    ) -> Result<(), NetError> {
        self.peer(conn)?.send(Frame::Datagram(message.0.clone()))
    }
    /// Publishes the first close reason to both handles.
    fn disconnect(&mut self, conn: ConnectionId, reason: String) {
        if let Ok(peer) = self.peer(conn) {
            let _ = peer.close.set(reason);
        }
    }
    /// Closes the integrated session.
    fn shutdown(&mut self) {
        self.disconnect(LOCAL, "server shutdown".into());
    }
}

impl NetClient for LocalClient {
    /// Delivers buffered frames followed by a single disconnect event.
    fn poll_events(&mut self, out: &mut Vec<ClientEvent>) {
        if let Some(reason) = self.0.as_mut().and_then(|peer| {
            peer.drain(|frame| {
                out.push(match frame {
                    Frame::Column(epoch, column) => {
                        ClientEvent::SharedColumn { epoch, column }
                    },
                    Frame::Control(bytes) => {
                        ClientEvent::Control(decode_frame(&bytes)?)
                    },
                    Frame::Stream(bytes) => {
                        ClientEvent::Stream(decode_frame(&bytes)?)
                    },
                    Frame::Datagram(bytes) => {
                        ClientEvent::Datagram(decode_frame(&bytes)?)
                    },
                });
                Ok(())
            })
        }) {
            self.0.take();
            out.push(ClientEvent::Disconnected(reason));
        }
    }
    /// Queues a client control frame.
    fn send_control(&mut self, message: ControlC2S) -> Result<(), NetError> {
        self.send_control_ref(&message)
    }
    /// Do not clone pending model settings while the receiver is busy.
    fn send_control_ref(
        &mut self,
        message: &ControlC2S,
    ) -> Result<(), NetError> {
        self.0
            .as_ref()
            .ok_or(NetError::Disconnected)?
            .control(message)
    }
    /// Queues a bounded pose update.
    fn send_datagram(&mut self, message: DatagramC2S) -> Result<(), NetError> {
        self.0
            .as_ref()
            .ok_or(NetError::Disconnected)?
            .send(Frame::Datagram(encode_frame(&message)?.into()))
    }
    /// Publishes the first close reason to both handles.
    fn disconnect(&mut self, reason: String) {
        if let Some(peer) = &self.0 {
            let _ = peer.close.set(reason);
        }
    }
    /// Reflects peer drop or explicit close without requiring a poll.
    fn is_connected(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|peer| peer.close.get().is_none())
    }
}
