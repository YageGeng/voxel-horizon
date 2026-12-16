//! Fixed-step inputs and ordered block actions sent to the simulation.

use super::NetSession;
use crate::net::PredictionBuffer;
use bevy::prelude::*;
use voxel_net::NetError;
use voxel_player::{LocalPlayer, RemoteBlockAction};
use voxel_protocol::{ControlC2S, DatagramC2S};

impl NetSession {
    /// Give the old head first access to recovered capacity, even while
    /// processing incoming terrain or avatar updates before gameplay runs.
    pub(super) fn enqueue_control(
        &mut self,
        action: ControlC2S,
    ) -> Result<(), String> {
        const LIMIT: usize = 512;
        if self.pending_controls.len() >= LIMIT {
            self.flush_controls()?;
            if self.pending_controls.len() >= LIMIT {
                return Err(
                    "server is not keeping up with reliable controls".into()
                );
            }
        }
        self.pending_controls.push_back(action);
        Ok(())
    }

    /// Leave a blocked suffix in order. A closed transport cannot be retried.
    fn flush_controls(&mut self) -> Result<(), String> {
        while let Some(action) = self.pending_controls.front() {
            match self.client.send_control_ref(action) {
                Ok(()) => {
                    // A full transport may revisit this head many times before accepting it.
                    self.block_receipts.sent(action);
                    self.pending_controls.pop_front();
                },
                Err(NetError::Full) => break,
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(())
    }

    /// ECS producers cannot return errors to the receive loop. Disconnect
    /// on failure so a later intent never overtakes an unsent one.
    pub(super) fn forward_controls(
        &mut self,
        actions: impl IntoIterator<Item = ControlC2S>,
    ) {
        let result = actions
            .into_iter()
            .try_for_each(|action| self.enqueue_control(action))
            .and_then(|()| self.flush_controls());
        if let Err(reason) = result {
            tracing::warn!("disconnecting client: {reason}");
            self.client.disconnect(reason);
        }
    }

    /// Publishes redundant fixed-step inputs after each prediction step.
    pub(in crate::net) fn publish(
        mut session: ResMut<'_, Self>,
        local: Query<'_, '_, &PredictionBuffer, With<LocalPlayer>>,
    ) {
        let Ok(buffer) = local.single() else {
            return;
        };
        let frames = buffer.batch();
        if frames.is_empty() {
            return;
        }
        if let Err(error) = session
            .client
            .send_datagram(DatagramC2S::InputBatch { frames })
            && !matches!(error, NetError::Full | NetError::Disconnected)
        {
            tracing::warn!("could not publish player inputs: {}", error);
        }
    }

    /// Delivers reliable block intents in order, retaining the unsent suffix under backpressure.
    pub(in crate::net) fn forward_actions(
        mut containers: MessageReader<
            '_,
            '_,
            voxel_player::RemoteContainerAction,
        >,
        mut actions: MessageReader<'_, '_, RemoteBlockAction>,
        mut session: ResMut<'_, Self>,
    ) {
        // Allocate feed sequence numbers only once; a full transport retries the queued value.
        let edits: Vec<_> = actions
            .read()
            .filter_map(|action| {
                Some(match *action {
                    RemoteBlockAction::FeedAnimal { id, slot, item } => session
                        .wildlife
                        .request(voxel_protocol::NetEntityId(id), slot, item)?,
                    RemoteBlockAction::SelectHotbar { slot } => {
                        ControlC2S::SelectHotbar { slot }
                    },
                    RemoteBlockAction::DropHeld { all } => {
                        ControlC2S::DropHeld { all }
                    },
                    RemoteBlockAction::StartMining {
                        cell,
                        expected,
                        slot,
                    } => ControlC2S::StartMining {
                        cell: cell.to_array(),
                        expected_state: expected.0,
                        tool_slot: slot,
                    },
                    RemoteBlockAction::CancelMining => ControlC2S::CancelMining,
                    RemoteBlockAction::FinishMining { cell, expected } => {
                        ControlC2S::FinishMining {
                            cell: cell.to_array(),
                            expected_state: expected.0,
                        }
                    },
                    RemoteBlockAction::PlaceBlock {
                        hit,
                        direction,
                        state,
                        sneaking,
                    } => ControlC2S::PlaceBlock {
                        target_cell: hit.cell.to_array(),
                        face: hit.face.index() as u8,
                        hit_point: hit.point.to_array(),
                        look_dir: direction.to_array(),
                        block_state: state.0,
                        sneaking,
                    },
                })
            })
            .collect();
        // Queue menu controls on the same ordered stream as block edits.
        use voxel_player::RemoteContainerAction;
        let menus = containers.read().map(|action| match *action {
            RemoteContainerAction::Open { cell } => ControlC2S::OpenContainer {
                cell: cell.to_array(),
            },
            RemoteContainerAction::OpenInventory => ControlC2S::OpenInventory,
            RemoteContainerAction::Close => ControlC2S::CloseContainer,
            RemoteContainerAction::Action { op } => {
                ControlC2S::ContainerAction { op }
            },
        });
        // An empty frame also retries any suffix left by the previous one.
        session.forward_controls(edits.into_iter().chain(menus));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_net::{NetServer, ServerEvent, local_pair};

    /// A bounded transport exposes ordering and overflow without a socket or renderer.
    fn connected() -> (App, impl NetServer) {
        let (server, client) = local_pair(1);
        let mut app = App::new();
        app.insert_resource(NetSession::new(Box::new(client), None))
            .add_message::<RemoteBlockAction>()
            .add_message::<voxel_player::RemoteContainerAction>()
            .add_systems(Update, NetSession::forward_actions);
        (app, server)
    }

    /// A duplicate click while the FIFO is blocked must not allocate a second request ID.
    #[test]
    fn wildlife_click_lock_survives_backpressure_without_consuming_a_block_ack()
    {
        use voxel_protocol::{FeedOutcome, NetEntityId};
        let (mut app, mut server) = connected();
        app.init_resource::<Time<Real>>();
        let intent = RemoteBlockAction::FeedAnimal {
            id: 93,
            slot: 3,
            item: 24,
        };
        for action in [
            RemoteBlockAction::SelectHotbar { slot: 3 },
            intent,
            intent,
            RemoteBlockAction::DropHeld { all: false },
        ] {
            app.world_mut().write_message(action);
        }
        let mut received = Vec::new();
        for _ in 0..4 {
            app.update();
            server.poll_events(&mut received);
        }
        assert!(matches!(
            received.as_slice(),
            [
                ServerEvent::Connected(_),
                ServerEvent::Control {
                    message: ControlC2S::SelectHotbar { slot: 3 },
                    ..
                },
                ServerEvent::Control {
                    message: ControlC2S::FeedAnimal {
                        id: NetEntityId(93),
                        request_id: 1,
                        ..
                    },
                    ..
                },
                ServerEvent::Control {
                    message: ControlC2S::DropHeld { all: false },
                    ..
                },
            ]
        ));
        app.world_mut().resource_scope(
            |world, mut session: Mut<'_, NetSession>| {
                // Resolve the pending intent through the same focused endpoint as receive.
                session.wildlife.result(
                    world,
                    NetEntityId(93),
                    1,
                    FeedOutcome::Gone,
                );
            },
        );
        app.world_mut().write_message(intent);
        app.update();
        received.clear();
        server.poll_events(&mut received);
        assert!(matches!(
            received.as_slice(),
            [ServerEvent::Control {
                message: ControlC2S::FeedAnimal { request_id: 2, .. },
                ..
            }]
        ));
    }

    /// A retried finish occupies one FIFO position, and a closed connection loses the tail.
    #[test]
    fn block_receipts_follow_successful_sends_under_backpressure() {
        use std::time::Instant;
        use voxel_block::BlockId;
        use voxel_player::BlockCommitted;

        let (mut app, mut server) = connected();
        let cell = IVec3::ZERO;
        let state = BlockId(9);
        for action in [
            RemoteBlockAction::StartMining {
                cell,
                expected: state,
                slot: 0,
            },
            RemoteBlockAction::FinishMining {
                cell,
                expected: state,
            },
            RemoteBlockAction::FinishMining {
                cell: IVec3::Y,
                expected: state,
            },
        ] {
            app.world_mut().write_message(action);
        }
        for remaining in [2, 1, 0] {
            for _ in 0..3 {
                app.update();
            }
            assert_eq!(
                app.world().resource::<NetSession>().pending_controls.len(),
                remaining
            );
            server.poll_events(&mut Vec::new());
        }
        {
            let mut session = app.world_mut().resource_mut::<NetSession>();
            let receipts = &mut session.block_receipts;
            assert_eq!(receipts.receive(cell, true, Instant::now()), None);
            assert_eq!(
                receipts.receive(cell, true, Instant::now()),
                Some(BlockCommitted::Break { cell, state })
            );
            assert_eq!(
                receipts.receive(IVec3::Y, true, Instant::now()),
                Some(BlockCommitted::Break {
                    cell: IVec3::Y,
                    state
                })
            );
            session.forward_controls([ControlC2S::FinishMining {
                cell: [0; 3],
                expected_state: state.0,
            }]);
        }
        app.init_resource::<voxel_ui::MultiplayerMenu>();
        NetSession::close(app.world_mut());
        assert!(!app.world().contains_resource::<NetSession>());
    }

    /// A stalled connection must fail explicitly instead of losing an ordered action.
    #[test]
    fn reliable_backlog_disconnects_instead_of_growing_without_limit() {
        let (mut app, _server) = connected();
        for _ in 0..1024 {
            app.world_mut()
                .write_message(RemoteBlockAction::DropHeld { all: false });
        }
        app.update();
        let session = app.world().resource::<NetSession>();
        assert!(!session.client.is_connected());
        assert!(session.pending_controls.len() <= 512);
    }

    /// A delta can request a repair before the frame's gameplay sender runs.
    /// The old head must use the newly available slot before accepting it.
    #[test]
    fn a_recovered_link_accepts_repairs_before_gameplay_dispatch() {
        use voxel_core::GameState;
        use voxel_protocol::{ChunkDelta, ChunkEpoch, ControlS2C, StreamS2C};
        let (mut app, mut server) = connected();
        let pack = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        app.insert_resource(pack.blocks)
            .init_resource::<voxel_world::ChunkMap>()
            .init_resource::<voxel_ui::MultiplayerMenu>()
            .insert_resource(NextState::<GameState>::Unchanged)
            .insert_resource(State::new(GameState::InGame));
        let epoch = ChunkEpoch(42);
        let world = app.world_mut();
        world.resource_mut::<NetSession>().epoch = Some(epoch);
        let mut events = Vec::new();
        server.poll_events(&mut events);
        let [ServerEvent::Connected(conn)] = events.as_slice() else {
            panic!("expected the local connection");
        };
        let conn = *conn;
        server
            .send_control(
                conn,
                ControlS2C::OpenColumn {
                    epoch,
                    key: [0; 2],
                    subscription: 0,
                },
            )
            .unwrap();
        NetSession::poll(world);
        // Establish a real revision gap. A delta preceding an absent baseline
        // now waits for its reliable snapshot instead of forcing a repair.
        voxel_world::RemoteChunks(world).install_snapshot(
            voxel_chunk::ChunkPos::default(),
            voxel_world::ChunkRevision(0),
            std::sync::Arc::new(voxel_chunk::Chunk::Uniform(
                voxel_block::BlockId::AIR,
            )),
        );
        for slot in 0..=512_u16 {
            world.write_message(RemoteBlockAction::SelectHotbar {
                slot: (slot % 9) as u8,
            });
        }
        app.update();
        assert_eq!(
            app.world().resource::<NetSession>().pending_controls.len(),
            512
        );
        events.clear();
        server.poll_events(&mut events);
        server
            .send_stream(
                conn,
                StreamS2C::ChunkDelta(
                    ChunkDelta::builder()
                        .epoch(epoch)
                        .subscription(0)
                        .pos([0; 3])
                        .base_rev(1)
                        .new_rev(2)
                        .edits(vec![(
                            1,
                            voxel_chunk::CellEdit::Set(
                                voxel_block::BlockId::AIR,
                            ),
                        )])
                        .build(),
                ),
            )
            .unwrap();
        NetSession::poll(app.world_mut());
        assert!(matches!(
            app.world().resource::<NextState<GameState>>(),
            NextState::Unchanged
        ));
        let session = app.world().resource::<NetSession>();
        assert!(session.client.is_connected());
        assert!(matches!(
            session.pending_controls.back(),
            Some(ControlC2S::RequestChunkResync { pos: [0, 0, 0], .. })
        ));
        server.poll_events(&mut events);
        assert!(matches!(
            events.as_slice(),
            [
                ServerEvent::Control {
                    message: ControlC2S::SelectHotbar { slot: 0 },
                    ..
                },
                ServerEvent::Control {
                    message: ControlC2S::SelectHotbar { slot: 1 },
                    ..
                }
            ]
        ));
    }

    /// Repeated retries must preserve the slot on either side of a gameplay action.
    #[test]
    fn stalled_actions_resume_in_the_original_order() {
        let (mut app, mut server) = connected();
        app.insert_resource(voxel_world::RemoteSpawn(Vec3::ZERO))
            .init_resource::<Time<Real>>()
            .add_systems(
                Update,
                NetSession::request_columns.after(NetSession::forward_actions),
            );
        {
            let mut session = app.world_mut().resource_mut::<NetSession>();
            session.epoch = Some(voxel_protocol::ChunkEpoch(42));
            session.terrain.requests.radius = 6;
        }
        for action in [
            RemoteBlockAction::SelectHotbar { slot: 2 },
            RemoteBlockAction::DropHeld { all: false },
            RemoteBlockAction::SelectHotbar { slot: 3 },
        ] {
            app.world_mut().write_message(action);
        }
        app.update();
        app.update();
        let mut received = Vec::new();
        for _ in 0..4 {
            server.poll_events(&mut received);
            app.update();
        }
        assert!(matches!(
            received.as_slice(),
            [
                ServerEvent::Connected(_),
                ServerEvent::Control {
                    message: ControlC2S::SelectHotbar { slot: 2 },
                    ..
                },
                ServerEvent::Control {
                    message: ControlC2S::DropHeld { all: false },
                    ..
                },
                ServerEvent::Control {
                    message: ControlC2S::SelectHotbar { slot: 3 },
                    ..
                },
                ServerEvent::Control {
                    message: ControlC2S::RequestColumns {
                        epoch: voxel_protocol::ChunkEpoch(42),
                        keys,
                    },
                    ..
                },
            ] if !keys.is_empty()
        ));
        assert!(
            app.world()
                .resource::<NetSession>()
                .pending_controls
                .is_empty()
        );
    }
}
