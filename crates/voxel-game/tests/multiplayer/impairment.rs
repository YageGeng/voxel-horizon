//! A polled link driven by the same manual clock as the headless client.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
use typed_builder::TypedBuilder;
use voxel_net::{ClientEvent, NetClient, NetError};
use voxel_protocol::{ControlC2S, ControlS2C, DatagramC2S, StreamS2C};

pub(super) const STEP: Duration = voxel_core::DayTime::TICK;

#[derive(TypedBuilder)]
pub(super) struct Traffic {
    #[builder(default)]
    pub acks: VecDeque<([i32; 3], bool)>,
    #[builder(default)]
    pub clock: Option<u64>,
    // Keep reliable evidence across polls even when a later despawn takes more than two frames.
    #[builder(default)]
    pub pickups: Vec<u16>,
    #[builder(default)]
    pub model_requests: usize,
    #[builder(default)]
    pub model_chunks: usize,
    /// Reliable short actions must be independent of dropped pose packets.
    #[builder(default)]
    pub meals: usize,
    pub up: DatagramPath,
    pub down: DatagramPath,
}

pub(super) struct DatagramPath {
    rng: fastrand::Rng,
    pub dropped: usize,
    // Wildlife exercises stronger loss without changing the established input fixtures.
    pub loss_percent: u8,
}

impl DatagramPath {
    /// Starts an independent impairment sequence for one direction of one link.
    pub fn seeded(seed: u64) -> Self {
        Self {
            rng: fastrand::Rng::with_seed(seed),
            dropped: 0,
            loss_percent: 2,
        }
    }

    /// Samples the configured loss and bounded jitter without consuming randomness for reliable frames.
    fn delay(&mut self, latency: Duration) -> Option<Duration> {
        if self.rng.u8(0..100) < self.loss_percent {
            self.dropped += 1;
            return None;
        }
        let jitter = self.rng.i32(-8..=8);
        let shift = Duration::from_millis(u64::from(jitter.unsigned_abs()));
        Some(if jitter < 0 {
            latency.saturating_sub(shift)
        } else {
            latency + shift
        })
    }
}

pub(super) enum Outgoing {
    Control(ControlC2S),
    Datagram(DatagramC2S),
}

#[derive(TypedBuilder)]
pub(super) struct ImpairedClient {
    inner: Box<dyn NetClient>,
    traffic: Arc<Mutex<Traffic>>,
    #[builder(default = Duration::from_millis(50))]
    delay: Duration,
    #[builder(default)]
    now: Duration,
    #[builder(default)]
    incoming: VecDeque<(Duration, ClientEvent)>,
    #[builder(default)]
    outgoing: VecDeque<(Duration, Outgoing)>,
}

impl NetClient for ImpairedClient {
    /// Advances one simulation step, forwards due writes and records delivered wire evidence.
    fn poll_events(&mut self, out: &mut Vec<ClientEvent>) {
        self.now += STEP;
        while self
            .outgoing
            .front()
            .is_some_and(|(due, _)| *due <= self.now)
        {
            let (_, message) = self.outgoing.pop_front().expect("due write");
            let result = match message {
                Outgoing::Control(control) => self.inner.send_control(control),
                Outgoing::Datagram(packet) => self.inner.send_datagram(packet),
            };
            result.expect("loopback link accepted delayed write");
        }
        let mut events = Vec::new();
        self.inner.poll_events(&mut events);
        for event in events {
            let delay = if matches!(event, ClientEvent::Datagram(_)) {
                self.traffic.lock().expect("traffic").down.delay(self.delay)
            } else {
                Some(self.delay)
            };
            if let Some(delay) = delay {
                let due = self.now + delay;
                // Equal deadlines retain arrival order for reliable control and stream frames.
                let index =
                    self.incoming.partition_point(|(time, _)| *time <= due);
                self.incoming.insert(index, (due, event));
            }
        }
        while self
            .incoming
            .front()
            .is_some_and(|(due, _)| *due <= self.now)
        {
            let (_, event) = self.incoming.pop_front().expect("due read");
            let mut traffic = self.traffic.lock().expect("traffic");
            match &event {
                ClientEvent::Control(ControlS2C::AnimalAte { .. }) => {
                    traffic.meals += 1
                },
                ClientEvent::Control(ControlS2C::PickupReceipt {
                    entries,
                    ..
                }) => {
                    traffic
                        .pickups
                        .extend(entries.iter().map(|entry| entry.count));
                },
                ClientEvent::Control(ControlS2C::BlockActionAck {
                    cell,
                    accepted,
                }) => traffic.acks.push_back((*cell, *accepted)),
                ClientEvent::Control(ControlS2C::DayTimeSync {
                    ticks, ..
                }) => traffic.clock = Some(*ticks),
                ClientEvent::Stream(StreamS2C::YsmPackChunk { .. }) => {
                    traffic.model_chunks += 1
                },
                // Transport-specific delta checks live in the dedicated replication tests.
                _ => {},
            }
            out.push(event);
        }
    }

    /// Keeps reliable writes in submission order at the configured one-way latency.
    fn send_control(&mut self, message: ControlC2S) -> Result<(), NetError> {
        // Count actual requests to distinguish a disk hit from a second successful transfer.
        if matches!(message, ControlC2S::RequestYsmPack { .. }) {
            self.traffic.lock().expect("traffic").model_requests += 1;
        }
        let due = self.now + self.delay;
        let index = self.outgoing.partition_point(|(time, _)| *time <= due);
        self.outgoing
            .insert(index, (due, Outgoing::Control(message)));
        Ok(())
    }

    /// Delays or drops an input batch according to this peer's seeded schedule.
    fn send_datagram(&mut self, message: DatagramC2S) -> Result<(), NetError> {
        if let Some(delay) =
            self.traffic.lock().expect("traffic").up.delay(self.delay)
        {
            let due = self.now + delay;
            let index = self.outgoing.partition_point(|(time, _)| *time <= due);
            self.outgoing
                .insert(index, (due, Outgoing::Datagram(message)));
        }
        Ok(())
    }

    /// Releases the underlying session on explicit shutdown.
    fn disconnect(&mut self, reason: String) {
        self.inner.disconnect(reason);
    }

    /// Reports the state of the real transport.
    fn is_connected(&self) -> bool {
        self.inner.is_connected()
    }
}
