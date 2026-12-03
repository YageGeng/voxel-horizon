//! A read-only mining timer and the one world edit it requests on completion.

use bevy::{ecs::system::SystemParam, prelude::*};
use std::time::Duration;
use typed_builder::TypedBuilder;
use voxel_assets::Items;
use voxel_block::{BlockId, Hardness};
use voxel_render::{CrackTarget, MiningCracks};
use voxel_world::{
    DroppedItem, MiningDebris, ReadVoxels, VoxelReader, VoxelWorld,
};

use super::{Clicks, CurrentAim};
use crate::HandSwing;

/// Presentation outputs updated alongside eligible input, including taps with no damage stage.
#[derive(SystemParam)]
pub(crate) struct MiningFeedback<'w> {
    cracks: ResMut<'w, MiningCracks>,
    swing: ResMut<'w, HandSwing>,
}

/// An eligible press stays armed between targets until released or interrupted by UI.
#[derive(Default, Resource)]
pub(crate) struct Mining {
    armed: bool,
    attempt: Option<Attempt>,
}

/// Only a new target starts a fresh clock and resolves its mining duration.
#[derive(TypedBuilder)]
struct Attempt {
    target: (IVec3, BlockId),
    duration: Duration,
    started: Duration,
    /// Game time of the next round of chips; a new target throws its first round at once.
    next_chips: Duration,
}

enum Damage {
    /// Fractional progress, and whether this frame throws a round of chips.
    InProgress(f64, bool),
    Complete,
}

/// A completed attempt requests a single edit and carries the expected target identity.
#[derive(Event)]
pub(crate) struct MinedBlock {
    cell: IVec3,
    state: BlockId,
}

impl MinedBlock {
    /// Rechecks reach, occlusion and state before removing the block or spawning its item.
    pub(crate) fn commit(
        event: On<'_, '_, Self>,
        aim: CurrentAim<'_, '_>,
        items: Res<'_, Items>,
        mut world: VoxelWorld<'_, '_>,
        mut commands: Commands<'_, '_>,
    ) {
        let Some((hit, _)) = aim.pick(&world.view()) else {
            return;
        };
        if hit.cell != event.cell || world.block(hit.cell) != Some(event.state)
        {
            return;
        }
        match world.set_block(hit.cell, BlockId::AIR) {
            Ok(old) if old != BlockId::AIR => {
                let registry = world.registry();
                let kind = registry.state(old).block;
                tracing::debug!(
                    "mined {} at {}",
                    registry.block(kind).name,
                    hit.cell
                );
                if let Some(drop) = items.0.block_item(kind).and_then(|item| {
                    DroppedItem::mined(item, hit.cell, hit.face)
                }) {
                    drop.spawn(&mut commands);
                }
                commands.trigger(MiningDebris::Break {
                    state: old,
                    cell: hit.cell,
                });
            }
            Ok(_) => {}
            Err(err) => {
                tracing::debug!("mining at {} failed: {}", hit.cell, err)
            }
        }
    }
}

impl Mining {
    /// Discards input and visual progress when leaving the world.
    pub(crate) fn reset(
        mut mining: ResMut<'_, Self>,
        mut feedback: MiningFeedback<'_>,
    ) {
        feedback.swing.cancel();
        *mining = Self::default();
        feedback.cracks.set_if_neq(MiningCracks::default());
    }

    /// Reads the current target and requests write access only by emitting a completed attempt.
    pub(crate) fn update(
        mut mining: ResMut<'_, Self>,
        mut feedback: MiningFeedback<'_>,
        clicks: Clicks<'_, '_>,
        time: Res<'_, Time<Virtual>>,
        world: VoxelReader<'_, '_>,
        mut commands: Commands<'_, '_>,
    ) {
        let held = clicks.mouse.pressed(MouseButton::Left);
        let fresh = clicks.mouse.just_pressed(MouseButton::Left);
        if !clicks.active() {
            if mining.armed || feedback.swing.phase(time.elapsed()).is_some() {
                Self::reset(mining, feedback);
            }
            return;
        }
        if !(fresh || held && mining.armed) {
            if mining.armed {
                *mining = Self::default();
                feedback.cracks.set_if_neq(MiningCracks::default());
            }
            return;
        }
        if fresh || clicks.target.0.is_some() {
            feedback.swing.strike(time.elapsed(), fresh);
        }
        // A complete subframe tap can harvest grass but cannot leave a crack on a harder block.
        if fresh {
            mining.attempt = None;
        }
        mining.armed = held;
        let view = world.view();
        let visible = clicks.target.0.and_then(|hit| {
            let state =
                view.block(hit.cell).filter(|&id| id != BlockId::AIR)?;
            match mining.advance((hit.cell, state), time.elapsed(), || {
                world.registry().block_of(state).hardness
            }) {
                Damage::InProgress(progress, chips) if held => {
                    if chips {
                        commands.trigger(MiningDebris::Hit {
                            state,
                            point: hit.point,
                            face: hit.face,
                        });
                    }
                    Some(
                        CrackTarget::new(hit.cell, state, progress)
                            .with_neighbors(world.registry(), |offset| {
                                view.block(hit.cell + offset)
                                    .unwrap_or(BlockId::AIR)
                            }),
                    )
                }
                Damage::InProgress(..) => None,
                Damage::Complete => {
                    commands.trigger(MinedBlock {
                        cell: hit.cell,
                        state,
                    });
                    None
                }
            }
        });
        if visible.is_none() {
            mining.attempt = None;
        }
        feedback.cracks.set_if_neq(MiningCracks(visible));
    }

    /// Game time between rounds of chips while a block holds.
    const CHIP_INTERVAL: Duration = Duration::from_millis(200);

    /// Advances game-clock time independently of target acquisition, rendering and editing.
    fn advance(
        &mut self,
        target: (IVec3, BlockId),
        now: Duration,
        hardness: impl FnOnce() -> Hardness,
    ) -> Damage {
        if self.attempt.as_ref().is_some_and(|a| a.target != target) {
            self.attempt = None;
        }
        let attempt = self.attempt.get_or_insert_with(|| {
            Attempt::builder()
                .target(target)
                .started(now)
                .duration(hardness().bare_hand_duration())
                .next_chips(now)
                .build()
        });
        let elapsed = now.saturating_sub(attempt.started);
        if elapsed >= attempt.duration {
            return Damage::Complete;
        }
        let chips = now >= attempt.next_chips;
        if chips {
            attempt.next_chips = now + Self::CHIP_INTERVAL;
        }
        Damage::InProgress(elapsed.div_duration_f64(attempt.duration), chips)
    }
}
