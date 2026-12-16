//! Per-peer reliable streams and bounded game-facing queues.

use super::*;
use quinn::{RecvStream, SendStream};
use voxel_protocol::{WireMessage, decode_frame, encode_frame};

pub(super) struct Peer<E> {
    pub connection: Connection,
    control: mpsc::Sender<Vec<u8>>,
    events: mpsc::Receiver<E>,
}

impl<E> Peer<E> {
    /// Creates independent bounded queues for this connection.
    pub(super) fn new(
        connection: Connection,
    ) -> (Self, mpsc::Receiver<Vec<u8>>, mpsc::Sender<E>) {
        let (control, writes) = mpsc::channel(64);
        let (events, reads) = mpsc::channel(64);
        (
            Self {
                connection,
                control,
                events: reads,
            },
            writes,
            events,
        )
    }

    /// Drains accepted events and reports the terminal reason once the driver exits.
    pub(super) fn poll(&mut self, out: &mut Vec<E>) -> Option<String> {
        // A producer refilling the queue must still yield to the next simulation tick.
        for _ in 0..=self.events.len() {
            match self.events.try_recv() {
                Ok(event) => out.push(event),
                Err(mpsc::error::TryRecvError::Empty) => return None,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    return Some(match self.connection.close_reason() {
                        Some(quinn::ConnectionError::ApplicationClosed(
                            close,
                        )) => {
                            String::from_utf8_lossy(&close.reason).into_owned()
                        },
                        Some(err) => err.to_string(),
                        None => "connection stopped".into(),
                    });
                },
            }
        }
        None
    }

    /// Enqueues an ordered frame with immediate backpressure.
    pub(super) fn control(
        &self,
        message: &impl WireMessage,
    ) -> Result<(), NetError> {
        if self.connection.close_reason().is_some() {
            return Err(NetError::Disconnected);
        }
        let permit = self.control.try_reserve().map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => NetError::Full,
            mpsc::error::TrySendError::Closed(_) => NetError::Disconnected,
        })?;
        permit.send(encode_frame(message)?);
        Ok(())
    }

    /// Applies the protocol budget before Quinn's path-MTU check.
    pub(super) fn datagram(
        &self,
        message: &impl WireMessage,
    ) -> Result<(), NetError> {
        self.connection
            .send_datagram(encode_frame(message)?.into())
            .map_err(NetError::transport)
    }
}

/// Connection and event sink shared by the asynchronous channel readers.
pub(super) struct Inbound<'a, E> {
    pub connection: &'a Connection,
    pub events: mpsc::Sender<E>,
}

impl<E> Inbound<'_, E> {
    /// Reads a complete protocol frame without trusting its allocation size.
    async fn read_frame<T: WireMessage>(
        &self,
        stream: &mut RecvStream,
    ) -> Result<T, NetError> {
        let mut header = [0; 4];
        stream
            .read_exact(&mut header)
            .await
            .map_err(NetError::transport)?;
        let size = u32::from_le_bytes(header) as usize;
        if size > T::MAX_FRAME_BYTES - 4 {
            return Err(voxel_protocol::ProtocolError::FrameTooLarge.into());
        }
        let mut frame = Vec::from(header);
        frame.resize(4 + size, 0);
        let (_, body) = frame.split_at_mut(4);
        stream.read_exact(body).await.map_err(NetError::transport)?;
        Ok(decode_frame(&frame)?)
    }

    /// Drives ordered reads and writes independently so a blocked write cannot stall a read.
    pub(super) async fn control<T: WireMessage>(
        &self,
        streams: (SendStream, RecvStream),
        mut writes: mpsc::Receiver<Vec<u8>>,
        event: impl Fn(T) -> E,
    ) -> Result<(), NetError> {
        let (mut send, mut recv) = streams;
        let reader = async {
            loop {
                let message = self.read_frame(&mut recv).await?;
                self.events
                    .send(event(message))
                    .await
                    .map_err(|_closed| NetError::Disconnected)?;
            }
        };
        let writer = async {
            while let Some(frame) = writes.recv().await {
                send.write_all(&frame).await.map_err(NetError::transport)?;
            }
            Err(NetError::Disconnected)
        };
        tokio::select! { result = reader => result, result = writer => result }
    }

    /// Drops unreliable updates when the simulation's bounded queue is full.
    pub(super) async fn datagrams<T: WireMessage>(
        &self,
        event: impl Fn(T) -> E,
    ) -> Result<(), NetError> {
        loop {
            let bytes = self
                .connection
                .read_datagram()
                .await
                .map_err(NetError::transport)?;
            let message = decode_frame(&bytes)?;
            if let Err(mpsc::error::TrySendError::Closed(_)) =
                self.events.try_send(event(message))
            {
                return Err(NetError::Disconnected);
            }
        }
    }
}

impl Inbound<'_, ClientEvent> {
    /// Reads independent bulk streams concurrently, including while the event queue is full.
    pub(super) async fn streams(&self) -> Result<(), NetError> {
        let mut readers = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                result = readers.join_next(), if !readers.is_empty() => {
                    if let Some(result) = result { result.map_err(NetError::transport)??; }
                }
                stream = self.connection.accept_uni(), if readers.len() < usize::from(BULK_LIMIT) => {
                    let mut stream = stream.map_err(NetError::transport)?;
                    let events = self.events.clone();
                    readers.spawn(async move {
                        let bytes = stream.read_to_end(StreamS2C::MAX_FRAME_BYTES).await.map_err(NetError::transport)?;
                        let message = decode_frame(&bytes)?;
                        events.send(ClientEvent::Stream(message)).await.map_err(|_closed| NetError::Disconnected)
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A protocol-19 greeting must close a loopback QUIC connection before admission.
    #[test]
    fn pre_wildlife_quic_peer_is_rejected_before_hello() {
        use std::time::{Duration, Instant};
        let mut server =
            QuicServer::bind(([127, 0, 0, 1], 0).into()).expect("local server");
        let client =
            QuicClient::connect(server.local_addr()).expect("test peer");
        let hello = ControlC2S::Hello {
            content_digest: voxel_protocol::ContentDigest([0; 32]),
            player_id: voxel_protocol::PlayerId::local(),
            display_name: "previous protocol".into(),
            view_radius: 2,
        };
        let current = encode_frame(&hello).expect("current greeting");
        let mut previous = current.clone();
        *previous.get_mut(4).expect("single byte version") = 19;
        client
            .peer
            .control
            .try_send(previous)
            .expect("old greeting");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut events = Vec::new();
        loop {
            server.poll_events(&mut events);
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, ServerEvent::Control { .. }))
            );
            if let Some(reason) = client.peer.connection.close_reason() {
                assert!(
                    reason
                        .to_string()
                        .contains("unsupported protocol version 19"),
                    "{reason}"
                );
                break;
            }
            assert!(Instant::now() < deadline, "old greeting was not rejected");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            decode_frame::<ControlC2S>(&current).expect("unaltered greeting"),
            hello
        );
    }
}
