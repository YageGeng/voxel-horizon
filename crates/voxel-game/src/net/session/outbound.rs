//! Fixed-step inputs and ordered block actions sent to the simulation.

use super::NetSession;
use crate::net::PredictionBuffer;
use bevy::prelude::*;
use voxel_net::NetError;
use voxel_player::{LocalPlayer, RemoteBlockAction};
use voxel_protocol::{ControlC2S, DatagramC2S};

impl NetSession {
    /// Publishes redundant fixed-step inputs at the protocol's 20 Hz cadence.
    pub(in crate::net) fn publish(
        mut session: ResMut<'_, Self>,
        time: Res<'_, Time<Real>>,
        local: Query<'_, '_, &PredictionBuffer, With<LocalPlayer>>,
    ) {
        if !session.timer.tick(time.delta()).just_finished() {
            return;
        }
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
        mut knapping: MessageReader<'_, '_, voxel_player::RemoteKnappingAction>,
        mut containers: MessageReader<
            '_,
            '_,
            voxel_player::RemoteContainerAction,
        >,
        mut actions: MessageReader<'_, '_, RemoteBlockAction>,
        mut session: ResMut<'_, Self>,
    ) {
        session
            .pending_controls
            .extend(actions.read().map(|action| match *action {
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
            }));
        // Queue menu controls on the same ordered stream as block edits.
        use voxel_player::RemoteContainerAction;
        session
            .pending_controls
            .extend(containers.read().map(|action| match *action {
                RemoteContainerAction::Open { cell } => {
                    ControlC2S::OpenContainer {
                        cell: cell.to_array(),
                    }
                },
                RemoteContainerAction::OpenInventory => {
                    ControlC2S::OpenInventory
                },
                RemoteContainerAction::Close => ControlC2S::CloseContainer,
                RemoteContainerAction::Action { op } => {
                    ControlC2S::ContainerAction { op }
                },
            }));
        // Keep flake intents on the same reliable queue across backpressure.
        use voxel_player::RemoteKnappingAction as Knap;
        session
            .pending_controls
            .extend(knapping.read().map(|action| match *action {
                Knap::Start => ControlC2S::StartKnapping,
                Knap::Choose(recipe) => {
                    ControlC2S::ChooseKnappingRecipe { recipe }
                },
                Knap::Strike(cell) => ControlC2S::KnapStrike { cell },
                Knap::Cancel => ControlC2S::CancelKnapping,
            }));
        while let Some(action) = session.pending_controls.pop_front() {
            if let Err(error) = session.client.send_control(action.clone()) {
                if matches!(error, NetError::Full) {
                    session.pending_controls.push_front(action);
                } else {
                    tracing::warn!("could not forward block action: {}", error);
                }
                break;
            }
        }
    }
}
