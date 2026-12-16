//! Quinn endpoints driven by private Tokio runtimes.

mod peer;
mod tls;

use super::*;
use peer::Peer;
use quinn::{Connection, Endpoint};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::{
    runtime::{Builder, Handle},
    sync::{Semaphore, mpsc, oneshot},
};
use typed_builder::TypedBuilder;
use voxel_protocol::encode_frame;

const BULK_LIMIT: u8 = 16;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Owns the private runtime thread and the endpoint it drains at shutdown.
pub struct Driver {
    endpoint: Endpoint,
    runtime: Handle,
    stop: oneshot::Sender<&'static [u8]>,
}

impl Driver {
    /// Runs an endpoint until its owning handle drops, then flushes QUIC closes.
    fn start(
        bind: impl FnOnce() -> std::io::Result<Endpoint>,
    ) -> Result<Self, NetError> {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(NetError::transport)?;
        let endpoint = {
            let _guard = runtime.enter();
            bind().map_err(NetError::transport)?
        };
        let handle = runtime.handle().clone();
        let draining = endpoint.clone();
        let (stop, stopped) = oneshot::channel::<&'static [u8]>();
        std::thread::Builder::new()
            .name("voxel-quic".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let reason = stopped.await.unwrap_or(b"transport dropped");
                    draining.close(0u8.into(), reason);
                    draining.wait_idle().await;
                })
            })
            .map_err(NetError::transport)?;
        Ok(Self {
            endpoint,
            runtime: handle,
            stop,
        })
    }
}

/// A server-side connection and its independent terrain transfer budget.
struct Remote {
    peer: Peer<ServerEvent>,
    bulk: Arc<Semaphore>,
}

impl Remote {
    /// Registers a connected peer before starting its independent channel readers.
    async fn accept(
        incoming: quinn::Incoming,
        accepted: mpsc::Sender<(ConnectionId, Remote)>,
    ) {
        let Ok(connection) = incoming.await else {
            return;
        };
        let id = ConnectionId(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        let (peer, writes, events) = Peer::new(connection.clone());
        let remote = Remote {
            peer,
            bulk: Arc::new(Semaphore::new(BULK_LIMIT.into())),
        };
        // Refuse excess handshakes instead of accumulating tasks behind a paused simulation.
        if accepted.try_send((id, remote)).is_err() {
            connection.close(1u8.into(), b"listener busy");
            return;
        }
        let inbound = peer::Inbound {
            connection: &connection,
            events,
        };
        // QUIC exposes the client-opened stream when the first Hello is written.
        let controls = async {
            let streams =
                connection.accept_bi().await.map_err(NetError::transport)?;
            inbound
                .control(streams, writes, |message| ServerEvent::Control {
                    conn: id,
                    message,
                })
                .await
        };
        let result = tokio::select! {
            _ = connection.closed() => return,
            result = controls => result,
            result = inbound.datagrams( |message| ServerEvent::Datagram {conn: id, message}) => result,
        };
        if let Err(err) = result
            && connection.close_reason().is_none()
        {
            connection.close(1u8.into(), err.to_string().as_bytes());
        }
    }
}

/// Listener accepting multiple LAN/IP peers on a private I/O thread.
#[derive(TypedBuilder)]
#[builder(builder_type(vis = ""), builder_method(vis = ""))]
pub struct QuicServer {
    #[builder(default, setter(strip_option))]
    driver: Option<Driver>,
    addr: SocketAddr,
    incoming: mpsc::Receiver<(ConnectionId, Remote)>,
    peers: HashMap<ConnectionId, Remote>,
    // Keep only a scalar when a connection leaves between reporting windows.
    #[builder(default)]
    retired_losses: u64,
}

impl QuicServer {
    /// Binds a UDP listener and begins accepting TLS sessions.
    pub fn bind(addr: SocketAddr) -> Result<Self, NetError> {
        let config = Self::tls_config()?;
        let driver = Driver::start(|| Endpoint::server(config, addr))?;
        let addr = driver.endpoint.local_addr().map_err(NetError::transport)?;
        let endpoint = driver.endpoint.clone();
        let (accepted, incoming) = mpsc::channel(64);
        driver.runtime.spawn(async move {
            while let Some(incoming) = endpoint.accept().await {
                tokio::spawn(Remote::accept(incoming, accepted.clone()));
            }
        });
        Ok(Self::builder()
            .driver(driver)
            .addr(addr)
            .incoming(incoming)
            .peers(HashMap::new())
            .build())
    }

    /// Returns the actual bound port, including ephemeral port assignments.
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Looks up a live peer before queuing outbound data.
    fn remote(&self, id: ConnectionId) -> Result<&Remote, NetError> {
        if self.driver.is_none() {
            return Err(NetError::Disconnected);
        }
        self.peers
            .get(&id)
            .filter(|remote| remote.peer.connection.close_reason().is_none())
            .ok_or(NetError::Disconnected)
    }
}

impl NetServer for QuicServer {
    /// Sample Quinn only at report time; its path statistics expose losses but not retransmits.
    fn lost_packets(&self) -> Option<u64> {
        Some(
            self.peers
                .values()
                .fold(self.retired_losses, |sum, remote| {
                    sum.saturating_add(
                        remote.peer.connection.stats().path.lost_packets,
                    )
                }),
        )
    }

    /// Publishes accepts first, then drains each peer's queue through terminal closure.
    fn poll_events(&mut self, out: &mut Vec<ServerEvent>) {
        while let Ok((id, remote)) = self.incoming.try_recv() {
            out.push(ServerEvent::Connected(id));
            self.peers.insert(id, remote);
        }
        self.peers.retain(|id, remote| {
            if let Some(reason) = remote.peer.poll(out) {
                // Retire the cumulative count with its peer to avoid a negative window delta.
                self.retired_losses = self.retired_losses.saturating_add(
                    remote.peer.connection.stats().path.lost_packets,
                );
                out.push(ServerEvent::Disconnected { conn: *id, reason });
                false
            } else {
                true
            }
        });
    }
    /// Enqueues control traffic on the persistent bidirectional stream.
    fn send_control(
        &mut self,
        conn: ConnectionId,
        message: ControlS2C,
    ) -> Result<(), NetError> {
        self.send_control_ref(conn, &message)
    }
    /// Keep large forecast payloads borrowed until the stream has capacity.
    fn send_control_ref(
        &mut self,
        conn: ConnectionId,
        message: &ControlS2C,
    ) -> Result<(), NetError> {
        self.remote(conn)?.peer.control(message)
    }
    /// Reserves one transfer slot until the peer acknowledges or stops this stream.
    fn send_stream_ref(
        &mut self,
        conn: ConnectionId,
        message: &StreamS2C,
    ) -> Result<(), NetError> {
        let remote = self.remote(conn)?;
        let permit = Arc::clone(&remote.bulk)
            .try_acquire_owned()
            .map_err(|_exhausted| NetError::Full)?;
        let bytes = encode_frame(message)?;
        let connection = remote.peer.connection.clone();
        self.driver
            .as_ref()
            .ok_or(NetError::Disconnected)?
            .runtime
            .spawn(async move {
                let _permit = permit;
                let result = async {
                    let mut stream = connection
                        .open_uni()
                        .await
                        .map_err(NetError::transport)?;
                    stream
                        .write_all(&bytes)
                        .await
                        .map_err(NetError::transport)?;
                    stream.finish().map_err(NetError::transport)?;
                    if stream
                        .stopped()
                        .await
                        .map_err(NetError::transport)?
                        .is_some()
                    {
                        return Err(NetError::transport(
                            "terrain transfer stopped",
                        ));
                    }
                    Ok(())
                }
                .await;
                if let Err(err) = result
                    && connection.close_reason().is_none()
                {
                    connection.close(1u8.into(), err.to_string().as_bytes());
                }
            });
        Ok(())
    }
    /// Sends the update in a native QUIC datagram.
    fn send_encoded_datagram(
        &mut self,
        conn: ConnectionId,
        message: &EncodedDatagram,
    ) -> Result<(), NetError> {
        self.remote(conn)?
            .peer
            .connection
            .send_datagram(message.0.clone())
            .map_err(|error| match error {
                quinn::SendDatagramError::ConnectionLost(_) => {
                    NetError::Disconnected
                },
                other => NetError::transport(other),
            })
    }
    /// Closes only the named connection.
    fn disconnect(&mut self, conn: ConnectionId, reason: String) {
        if let Ok(remote) = self.remote(conn) {
            remote.peer.connection.close(0u8.into(), reason.as_bytes());
        }
    }
    /// Stops the listener and begins draining all its connections.
    fn shutdown(&mut self) {
        if let Some(driver) = self.driver.take() {
            let _ = driver.stop.send(b"server shutdown");
        }
    }
}

/// The driver stays owned by the pending handshake so cancellation closes its endpoint.
struct Handshake {
    driver: Driver,
    ready: oneshot::Receiver<Result<Peer<ClientEvent>, NetError>>,
}

/// Direct-IP client with synchronous or cancellable setup and non-blocking ticks.
pub struct QuicClient {
    _driver: Driver,
    peer: Peer<ClientEvent>,
    notified: bool,
}

impl QuicClient {
    /// Completes the handshake on the I/O thread before returning the client.
    pub fn connect(addr: SocketAddr) -> Result<Self, NetError> {
        let Handshake { driver, ready } = Self::handshake(addr)?;
        let peer = ready.blocking_recv().map_err(NetError::transport)??;
        Ok(Self {
            _driver: driver,
            peer,
            notified: false,
        })
    }

    /// Let a title-screen task release its QUIC driver immediately when cancelled.
    pub async fn connect_async(addr: SocketAddr) -> Result<Self, NetError> {
        let Handshake { driver, ready } = Self::handshake(addr)?;
        let peer = ready.await.map_err(NetError::transport)??;
        Ok(Self {
            _driver: driver,
            peer,
            notified: false,
        })
    }

    /// Launch the driver and transfer its ownership to the waiting caller.
    fn handshake(addr: SocketAddr) -> Result<Handshake, NetError> {
        let local = if addr.is_ipv4() {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V6(Ipv6Addr::UNSPECIFIED)
        };
        let config = Self::tls_config()?;
        let driver =
            Driver::start(|| Endpoint::client(SocketAddr::new(local, 0)))?;
        let endpoint = driver.endpoint.clone();
        let (ready, result) = oneshot::channel();
        driver
            .runtime
            .spawn(Self::run(endpoint, config, addr, ready));
        Ok(Handshake {
            driver,
            ready: result,
        })
    }
    /// Delivers the handshake outcome to the caller and drives all inbound channels.
    async fn run(
        endpoint: Endpoint,
        config: quinn::ClientConfig,
        addr: SocketAddr,
        ready: oneshot::Sender<Result<Peer<ClientEvent>, NetError>>,
    ) {
        let setup: Result<_, NetError> = async {
            let connection = endpoint
                .connect_with(config, addr, "localhost")
                .map_err(NetError::transport)?
                .await
                .map_err(NetError::transport)?;
            let streams =
                connection.open_bi().await.map_err(NetError::transport)?;
            Ok((connection, streams))
        }
        .await;
        let (connection, streams) = match setup {
            Ok(pair) => pair,
            Err(err) => {
                let _ = ready.send(Err(err));
                return;
            },
        };
        let (peer, writes, events) = Peer::new(connection.clone());
        if ready.send(Ok(peer)).is_err() {
            return;
        }
        let inbound = peer::Inbound {
            connection: &connection,
            events,
        };
        let result = tokio::select! {
            _ = connection.closed() => return,
            result = inbound.control(streams, writes, ClientEvent::Control) => result,
            result = inbound.datagrams( ClientEvent::Datagram) => result,
            result = inbound.streams() => result,
        };
        if let Err(err) = result
            && connection.close_reason().is_none()
        {
            connection.close(1u8.into(), err.to_string().as_bytes());
        }
    }
}

impl NetClient for QuicClient {
    /// Drains messages and emits the close exactly once.
    fn poll_events(&mut self, out: &mut Vec<ClientEvent>) {
        if !self.notified
            && let Some(reason) = self.peer.poll(out)
        {
            self.notified = true;
            out.push(ClientEvent::Disconnected(reason));
        }
    }
    /// Queues ordered client control traffic.
    fn send_control(&mut self, message: ControlC2S) -> Result<(), NetError> {
        self.send_control_ref(&message)
    }
    /// Reuse the queued payload while waiting for a stream permit.
    fn send_control_ref(
        &mut self,
        message: &ControlC2S,
    ) -> Result<(), NetError> {
        self.peer.control(message)
    }
    /// Sends a native QUIC pose datagram.
    fn send_datagram(&mut self, message: DatagramC2S) -> Result<(), NetError> {
        self.peer.datagram(&message)
    }
    /// Starts graceful application closure.
    fn disconnect(&mut self, reason: String) {
        self.peer.connection.close(0u8.into(), reason.as_bytes());
    }
    /// Checks the Quinn connection directly between polls.
    fn is_connected(&self) -> bool {
        self.peer.connection.close_reason().is_none()
    }
}
