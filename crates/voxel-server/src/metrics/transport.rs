//! Observe actual send results at the game-facing boundary for built-in and custom transports.

use bevy::{ecs::system::SystemParam, prelude::*};
use voxel_net::{
    ConnectionId, EncodedDatagram, NetError, NetServer, ServerEvent,
};
use voxel_protocol::{
    ChunkEpoch, ColumnData, ControlS2C, DatagramS2C, StreamS2C,
};

use crate::ServerTransport;

/// Shared only by systems that already require exclusive transport access.
#[derive(Resource, Default)]
pub(super) struct Sends {
    pub queued: u64,
    pub full: u64,
}

impl Sends {
    /// Count retries as backpressure only if an actual enqueue returned Full.
    fn observe(
        &mut self,
        result: Result<(), NetError>,
    ) -> Result<(), NetError> {
        match &result {
            Ok(()) => self.queued += 1,
            Err(NetError::Full) => self.full += 1,
            Err(_) => {},
        }
        result
    }
}

/// Preserve borrowed frames and the integrated zero-copy path while metering sends.
#[derive(SystemParam)]
pub(crate) struct ServerIo<'w> {
    transport: ResMut<'w, ServerTransport>,
    sends: ResMut<'w, Sends>,
}

impl NetServer for ServerIo<'_> {
    /// Consult the live mux for every peer, including after opening to LAN.
    fn shares_columns(&self, conn: ConnectionId) -> bool {
        self.transport.endpoint().shares_columns(conn)
    }

    /// Charge a local handoff as one message without introducing a codec.
    fn send_shared_column(
        &mut self,
        conn: ConnectionId,
        epoch: ChunkEpoch,
        column: ColumnData,
    ) -> Result<(), NetError> {
        self.sends.observe(
            self.transport
                .host()
                .send_shared_column(conn, epoch, column),
        )
    }

    /// Inbound delivery is not an outgoing queue operation.
    fn poll_events(&mut self, out: &mut Vec<ServerEvent>) {
        self.transport.host().poll_events(out);
    }

    /// Forward owned controls without changing the transport's allocation strategy.
    fn send_control(
        &mut self,
        conn: ConnectionId,
        message: ControlS2C,
    ) -> Result<(), NetError> {
        self.sends
            .observe(self.transport.host().send_control(conn, message))
    }

    /// Keep a blocked control at the head of the caller's reliable queue.
    fn send_control_ref(
        &mut self,
        conn: ConnectionId,
        message: &ControlS2C,
    ) -> Result<(), NetError> {
        self.sends
            .observe(self.transport.host().send_control_ref(conn, message))
    }

    /// Count accepted stream fragments independently of baseline encodes.
    fn send_stream_ref(
        &mut self,
        conn: ConnectionId,
        message: &StreamS2C,
    ) -> Result<(), NetError> {
        self.sends
            .observe(self.transport.host().send_stream_ref(conn, message))
    }

    /// Preserve custom datagram implementations as well as the default shared encoder.
    fn send_datagram(
        &mut self,
        conn: ConnectionId,
        message: DatagramS2C,
    ) -> Result<(), NetError> {
        self.sends
            .observe(self.transport.host().send_datagram(conn, message))
    }

    /// Each recipient can accept or refuse a shared frame independently.
    fn send_encoded_datagram(
        &mut self,
        conn: ConnectionId,
        message: &EncodedDatagram,
    ) -> Result<(), NetError> {
        self.sends
            .observe(self.transport.host().send_encoded_datagram(conn, message))
    }

    /// Keep session termination under the original endpoint's ownership.
    fn disconnect(&mut self, conn: ConnectionId, reason: String) {
        self.transport.host().disconnect(conn, reason);
    }

    /// Leave transport draining to its driver.
    fn shutdown(&mut self) {
        self.transport.host().shutdown();
    }
}
