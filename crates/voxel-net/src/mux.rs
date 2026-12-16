//! Routes integrated and LAN connections through one simulation-facing handle.

use super::*;
use std::net::SocketAddr;

/// Hosts the integrated connection and an optional live LAN listener.
pub struct ServerMux {
    local: LocalServer,
    quic: Option<QuicServer>,
    stopped: bool,
}

impl ServerMux {
    /// Starts in integrated single-player mode.
    pub fn new(local: LocalServer) -> Self {
        Self {
            local,
            quic: None,
            stopped: false,
        }
    }

    /// Opens the running simulation to LAN while preserving all existing peers.
    pub fn attach_quic(
        &mut self,
        server: QuicServer,
    ) -> Result<SocketAddr, NetError> {
        if self.stopped {
            return Err(NetError::Disconnected);
        }
        if self.quic.is_some() {
            return Err(NetError::transport("LAN listener already attached"));
        }
        let addr = server.local_addr();
        self.quic = Some(server);
        Ok(addr)
    }

    /// Reports the LAN address after a listener has been attached.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.quic
            .as_ref()
            .filter(|_| !self.stopped)
            .map(QuicServer::local_addr)
    }

    /// Resolves the reserved local ID separately from remote session IDs.
    fn route(
        &mut self,
        id: ConnectionId,
    ) -> Result<&mut dyn NetServer, NetError> {
        if id == LOCAL {
            return Ok(&mut self.local);
        }
        Ok(self.quic.as_mut().ok_or(NetError::Disconnected)?)
    }
}

impl NetServer for ServerMux {
    /// Integrated traffic never traverses QUIC; only a live LAN endpoint has path losses.
    fn lost_packets(&self) -> Option<u64> {
        self.quic.as_ref().and_then(NetServer::lost_packets)
    }

    /// A LAN listener must never inherit the in-process player's shared data path.
    fn shares_columns(&self, conn: ConnectionId) -> bool {
        !self.stopped && self.local.shares_columns(conn)
    }

    /// Route shared data exclusively through the integrated endpoint.
    fn send_shared_column(
        &mut self,
        conn: ConnectionId,
        epoch: ChunkEpoch,
        column: ColumnData,
    ) -> Result<(), NetError> {
        if !self.shares_columns(conn) {
            return Err(NetError::Disconnected);
        }
        self.local.send_shared_column(conn, epoch, column)
    }

    /// Polls both transports on each simulation tick.
    fn poll_events(&mut self, out: &mut Vec<ServerEvent>) {
        self.local.poll_events(out);
        if let Some(server) = &mut self.quic {
            server.poll_events(out);
        }
    }
    /// Routes reliable control to its owning transport.
    fn send_control(
        &mut self,
        conn: ConnectionId,
        message: ControlS2C,
    ) -> Result<(), NetError> {
        self.route(conn)?.send_control(conn, message)
    }
    /// Preserve borrowed control frames through local and remote retries.
    fn send_control_ref(
        &mut self,
        conn: ConnectionId,
        message: &ControlS2C,
    ) -> Result<(), NetError> {
        self.route(conn)?.send_control_ref(conn, message)
    }
    /// Routes a terrain transfer to its owning transport.
    fn send_stream_ref(
        &mut self,
        conn: ConnectionId,
        message: &StreamS2C,
    ) -> Result<(), NetError> {
        self.route(conn)?.send_stream_ref(conn, message)
    }
    /// Routes unreliable traffic to its owning transport.
    fn send_encoded_datagram(
        &mut self,
        conn: ConnectionId,
        message: &EncodedDatagram,
    ) -> Result<(), NetError> {
        self.route(conn)?.send_encoded_datagram(conn, message)
    }
    /// Closes one peer while preserving the other sessions.
    fn disconnect(&mut self, conn: ConnectionId, reason: String) {
        if let Ok(server) = self.route(conn) {
            server.disconnect(conn, reason);
        }
    }
    /// Shuts down both integrated and remote sessions.
    fn shutdown(&mut self) {
        self.stopped = true;
        self.local.shutdown();
        if let Some(server) = &mut self.quic {
            server.shutdown();
        }
    }
}
