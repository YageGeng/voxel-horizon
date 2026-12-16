//! Ordered sparse replacements outside the full-resolution interest window.
use super::ChunkDelivery;
use bevy::prelude::Vec3Swizzles;
use voxel_net::NetError;
use voxel_protocol::{ChunkEpoch, ControlS2C};
use voxel_world::{LandmarkCursor, LandmarkWindow};

/// A peer owns just its cursor. Only successful reliable sends advance it.
#[derive(Default)]
pub(crate) struct LandmarkInterest(pub(super) LandmarkCursor);

impl LandmarkInterest {
    const PER_TICK: usize = 4;

    /// Keep a distance-ordered suffix under backpressure without pinning stale payloads.
    pub(super) fn sync(
        &mut self,
        epoch: ChunkEpoch,
        ctx: &mut ChunkDelivery<'_, '_, '_>,
    ) -> Result<(), NetError> {
        let mut sent = 0;
        let mut result = Ok(());
        ctx.landmarks.diff(
            &mut self.0,
            LandmarkWindow::peer(ctx.center.0.xz()),
            |pos, cells| {
                if sent >= Self::PER_TICK {
                    return false;
                }
                result = ctx.host.send_control(
                    ctx.conn,
                    ControlS2C::Landmark {
                        epoch,
                        pos: pos.0.to_array(),
                        cells: cells.map_or_else(Vec::new, |c| c.to_vec()),
                    },
                );
                sent += 1;
                result.is_ok()
            },
        );
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunks::Loaded;
    use bevy::{ecs::system::SystemState, prelude::*};
    use voxel_block::BlockId;
    use voxel_chunk::{ChunkPos, LandmarkCell, LandmarkMask};
    use voxel_net::{ClientEvent, ConnectionId, NetClient, local_pair};
    use voxel_world::{ChunkMap, Landmarks};

    /// A blocked replacement must not be committed to the peer's visible set.
    /// Demolition supersedes that replacement before the next available slot.
    #[test]
    fn full_control_queue_coalesces_to_the_latest_landmark() {
        let mut world = World::new();
        let mut state = SystemState::<Loaded<'_, '_>>::new(&mut world);
        let chunks = state.get(&world).expect("empty chunk query");
        let map = ChunkMap::default();
        let (mut server, mut client) = local_pair(1);
        let mut interest = LandmarkInterest::default();
        // Landmark-only sends also use the shared column delivery context.
        let mut metrics = crate::metrics::ServerTickMetrics::default();
        let mut send = |landmarks: &Landmarks| {
            let mut ctx = ChunkDelivery::builder()
                .center(ChunkPos::default())
                .margin(0)
                .host(&mut server)
                .metrics(&mut metrics)
                .conn(ConnectionId(0))
                .map(&map)
                .chunks(&chunks)
                .landmarks(landmarks)
                .build();
            interest.sync(ChunkEpoch(17), &mut ctx)
        };
        let pos = ChunkPos(IVec3::new(-12, 7, 3));
        let cell = |id| LandmarkCell {
            index: 3,
            solids: LandmarkMask {
                bits: 2,
                state: BlockId(id),
            },
            lights: LandmarkMask::default(),
        };
        let mut landmarks = Landmarks::default();
        landmarks.replace(pos, vec![cell(5)]);
        send(&landmarks).unwrap();
        landmarks.replace(pos, vec![cell(6)]);
        assert!(matches!(send(&landmarks), Err(NetError::Full)));
        landmarks.replace(pos, Vec::new());
        assert!(matches!(send(&landmarks), Err(NetError::Full)));
        let mut frames = Vec::new();
        client.poll_events(&mut frames);
        send(&landmarks).unwrap();
        send(&landmarks).unwrap();
        client.poll_events(&mut frames);
        assert_eq!(frames.len(), 2);
        for (frame, expected) in frames.iter().zip([vec![cell(5)], Vec::new()])
        {
            assert!(
                matches!(frame,ClientEvent::Control(ControlS2C::Landmark {epoch:ChunkEpoch(17),pos:key,cells}) if *key==pos.0.to_array() && *cells==expected)
            );
        }
    }
}
