//! Synchronous game-facing handles for local and QUIC multiplayer transports.

mod local;
mod mux;
mod quic;

pub use local::{LocalClient, LocalServer, local_pair};
pub use mux::ServerMux;
pub use quic::{QuicClient, QuicServer};

use voxel_protocol::{
    ChunkEpoch, ColumnData, ControlC2S, ControlS2C, DatagramC2S, DatagramS2C,
    ProtocolError, StreamS2C,
};

/// Immutable framed server update shared by local queues and QUIC connections.
pub struct EncodedDatagram(bytes::Bytes);

impl EncodedDatagram {
    /// Returns the number of bytes queued per recipient, including the frame prefix.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Reports whether the underlying frame contains any bytes.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Encodes and validates the packet before it is distributed to recipients.
    pub fn encode(message: &DatagramS2C) -> Result<Self, NetError> {
        Ok(Self(voxel_protocol::encode_frame(message)?.into()))
    }
}

/// Identifies a peer for the lifetime of its connection.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct ConnectionId(pub u64);

// Reserve zero for the single integrated player across LAN listener changes.
const LOCAL: ConnectionId = ConnectionId(0);

/// Failure to encode, enqueue or transport a message.
#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error("peer disconnected")]
    Disconnected,
    #[error("transport queue full")]
    Full,
    #[error("transport error: {0}")]
    Transport(String),
}

impl NetError {
    /// Retains backend diagnostics across the synchronous API boundary.
    fn transport(error: impl std::fmt::Display) -> Self {
        Self::Transport(error.to_string())
    }
}

/// An event delivered to the authoritative simulation.
#[derive(Debug, PartialEq)]
pub enum ServerEvent {
    Connected(ConnectionId),
    Control {
        conn: ConnectionId,
        message: ControlC2S,
    },
    Datagram {
        conn: ConnectionId,
        message: DatagramC2S,
    },
    Disconnected {
        conn: ConnectionId,
        reason: String,
    },
}

/// An event delivered to a player's simulation.
#[derive(Debug, PartialEq)]
pub enum ClientEvent {
    /// Internal only. This variant can never be constructed by decoding a remote frame.
    SharedColumn {
        epoch: ChunkEpoch,
        column: ColumnData,
    },
    Control(ControlS2C),
    Stream(StreamS2C),
    Datagram(DatagramS2C),
    Disconnected(String),
}

/// Non-blocking server transport used by the simulation tick.
pub trait NetServer: Send + Sync {
    /// Cumulative QUIC path losses, including retired peers. This is not a retransmit count.
    fn lost_packets(&self) -> Option<u64> {
        None
    }

    /// Only a transport that owns the local endpoint may opt into shared snapshots.
    fn shares_columns(&self, _conn: ConnectionId) -> bool {
        false
    }
    /// Deliver a column by ownership transfer on the existing ordered local queue.
    fn send_shared_column(
        &mut self,
        _conn: ConnectionId,
        _epoch: ChunkEpoch,
        _column: ColumnData,
    ) -> Result<(), NetError> {
        Err(NetError::Transport(
            "shared terrain requires an integrated connection".into(),
        ))
    }
    /// Appends available lifecycle and message events.
    fn poll_events(&mut self, out: &mut Vec<ServerEvent>);
    /// Queues an ordered control message.
    fn send_control(
        &mut self,
        conn: ConnectionId,
        message: ControlS2C,
    ) -> Result<(), NetError>;
    /// Borrow a queued message so a full transport need not copy its payload.
    fn send_control_ref(
        &mut self,
        conn: ConnectionId,
        message: &ControlS2C,
    ) -> Result<(), NetError> {
        self.send_control(conn, message.clone())
    }
    /// Queues an independent bulk transfer.
    fn send_stream(
        &mut self,
        conn: ConnectionId,
        message: StreamS2C,
    ) -> Result<(), NetError> {
        self.send_stream_ref(conn, &message)
    }
    /// Encodes a borrowed transfer so callers can retain ownership on backpressure.
    fn send_stream_ref(
        &mut self,
        conn: ConnectionId,
        message: &StreamS2C,
    ) -> Result<(), NetError>;
    /// Submits a loss-tolerant update.
    fn send_datagram(
        &mut self,
        conn: ConnectionId,
        message: DatagramS2C,
    ) -> Result<(), NetError> {
        self.send_encoded_datagram(conn, &EncodedDatagram::encode(&message)?)
    }
    /// Queues a shared wire frame without copying its payload.
    fn send_encoded_datagram(
        &mut self,
        conn: ConnectionId,
        message: &EncodedDatagram,
    ) -> Result<(), NetError>;
    /// Closes a single peer.
    fn disconnect(&mut self, conn: ConnectionId, reason: String);
    /// Stops accepting peers and closes active connections.
    fn shutdown(&mut self);
}

/// Non-blocking client transport used by the simulation tick.
pub trait NetClient: Send + Sync {
    /// Appends available messages and close notifications.
    fn poll_events(&mut self, out: &mut Vec<ClientEvent>);
    /// Queues an ordered control message.
    fn send_control(&mut self, message: ControlC2S) -> Result<(), NetError>;
    /// Keep the pending head owned by the client until the send succeeds.
    fn send_control_ref(
        &mut self,
        message: &ControlC2S,
    ) -> Result<(), NetError> {
        self.send_control(message.clone())
    }
    /// Submits a loss-tolerant update.
    fn send_datagram(&mut self, message: DatagramC2S) -> Result<(), NetError>;
    /// Closes the session with a peer-visible reason.
    fn disconnect(&mut self, reason: String);
    /// Reports whether the session remains open.
    fn is_connected(&self) -> bool;
}
