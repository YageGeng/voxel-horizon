//! A read-only mining timer and the one world edit it requests on completion.

use bevy::{ecs::system::SystemParam, prelude::*};
use std::time::Duration;
use typed_builder::TypedBuilder;
use voxel_assets::{Items, Tool};
use voxel_block::{BlockId, BlockRegistry, Hardness};
use voxel_particles::MiningDebris;
use voxel_render::{CrackTarget, MiningCracks};
use voxel_world::{DroppedItem, ReadVoxels, VoxelReader, VoxelWorld};

use super::{Clicks, CurrentAim, HeldBlock};
use crate::{HandSwing, HotbarSelection, Inventory};

/// Presentation outputs updated alongside eligible input, including taps with no damage stage.
#[derive(SystemParam)]
pub(crate) struct MiningFeedback<'w> {
    cracks: ResMut<'w, MiningCracks>,
    swing: ResMut<'w, HandSwing>,
}

/// The selected hotbar item; its tool, if any, sets how fast a block breaks and whether it
/// drops.
#[derive(SystemParam)]
pub(crate) struct MiningHand<'w> {
    inventory: Res<'w, Inventory>,
    selection: Res<'w, HotbarSelection>,
    items: Res<'w, Items>,
}

impl MiningHand<'_> {
    /// The tool in hand; `None` for an empty hand and for items that are not tools.
    fn tool(&self) -> Option<Tool> {
        let item = self.inventory.selected(&self.selection)?;
        self.items.0.get(item)?.tool
    }
}

/// An eligible press stays armed between targets until released or interrupted by UI.
#[derive(Default, Resource)]
pub(crate) struct Mining {
    armed: bool,
    attempt: Option<Attempt>,
}

/// Only a new target starts a fresh clock and resolves its mining duration and drop.
#[derive(TypedBuilder)]
struct Attempt {
    /// Cell, state and held tool. Switching tools restarts the clock; picking up a block
    /// into the empty held slot does not.
    target: (IVec3, BlockId, Option<Tool>),
    duration: Duration,
    /// Whether the held item harvests the block, so it drops when broken.
    drops: bool,
    started: Duration,
    /// Game time of the next round of chips; a new target throws its first round at once.
    next_chips: Duration,
}

enum Damage {
    /// Fractional progress, and whether this frame throws a round of chips.
    InProgress(f64, bool),
    /// The block breaks, dropping itself when harvested.
    Complete(bool),
}

/// A completed attempt requests a single edit and carries the expected target identity.
#[derive(Event)]
pub(crate) struct MinedBlock {
    cell: IVec3,
    state: BlockId,
    /// Whether the held item harvested the block when the attempt began.
    drops: bool,
}

impl MinedBlock {
    /// Rechecks reach, occlusion and state before removing the block, then spawns its item
    /// if it was harvested and wears the tool in hand if the block took time to break.
    pub(crate) fn commit(
        event: On<'_, '_, Self>,
        aim: CurrentAim<'_, '_>,
        mut held: HeldBlock<'_>,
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
                    "mined {} at {}{}",
                    registry.block(kind).name,
                    hit.cell,
                    if event.drops { "" } else { " without a drop" }
                );
                if event.drops
                    && let Some(drop) =
                        held.items.0.block_drop(kind).and_then(|item| {
                            DroppedItem::mined(item, hit.cell, hit.face)
                        })
                {
                    drop.spawn(&mut commands);
                }
                // Blocks that break on contact, like grass, do not wear tools.
                if registry.block(kind).hardness != Hardness::ZERO {
                    held.wear_tool();
                }
                commands.trigger(MiningDebris::Break {
                    state: old,
                    cell: hit.cell,
                });
            },
            Ok(_) => {},
            Err(err) => {
                tracing::debug!("mining at {} failed: {}", hit.cell, err)
            },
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
    #[expect(
        clippy::too_many_arguments,
        reason = "the held tool needs its own read-only view: `HeldBlock` borrows the inventory mutably beside `Clicks`"
    )]
    pub(crate) fn update(
        mut mining: ResMut<'_, Self>,
        mut feedback: MiningFeedback<'_>,
        clicks: Clicks<'_, '_>,
        hand: MiningHand<'_>,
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
        let tool = hand.tool();
        let view = world.view();
        let visible = clicks.target.0.and_then(|hit| {
            let state =
                view.block(hit.cell).filter(|&id| id != BlockId::AIR)?;
            match mining.advance(
                (hit.cell, state, tool),
                time.elapsed(),
                || Self::breaking(world.registry(), state, tool),
            ) {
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
                },
                Damage::InProgress(..) => None,
                Damage::Complete(drops) => {
                    commands.trigger(MinedBlock {
                        cell: hit.cell,
                        state,
                        drops,
                    });
                    None
                },
            }
        });
        if visible.is_none() {
            mining.attempt = None;
        }
        feedback.cracks.set_if_neq(MiningCracks(visible));
    }

    /// Mining time of `state` with `tool` in hand, and whether the block then drops, like
    /// Vanilla tool rules. A tool whose tag holds the block mines it at its speed and
    /// harvests it, unless the block is too hard for the tool's tier; otherwise the block
    /// mines at hand speed. A block that does not require a tool always drops.
    fn breaking(
        registry: &BlockRegistry,
        state: BlockId,
        tool: Option<Tool>,
    ) -> (Duration, bool) {
        let block = registry.block_of(state);
        let tool = tool.filter(|tool| registry.has_tag(state, tool.blocks));
        let harvests = tool.is_some_and(|tool| {
            !tool
                .incorrect
                .is_some_and(|tag| registry.has_tag(state, tag))
        });
        let drops = harvests || !block.requires_tool;
        let speed = tool.map_or(1.0, |tool| tool.speed);
        (block.hardness.duration(speed, drops), drops)
    }

    /// Game time between rounds of chips while a block holds.
    const CHIP_INTERVAL: Duration = Duration::from_millis(200);

    /// Advances game-clock time independently of target acquisition, rendering and editing.
    fn advance(
        &mut self,
        target: (IVec3, BlockId, Option<Tool>),
        now: Duration,
        breaking: impl FnOnce() -> (Duration, bool),
    ) -> Damage {
        if self.attempt.as_ref().is_some_and(|a| a.target != target) {
            self.attempt = None;
        }
        let attempt = self.attempt.get_or_insert_with(|| {
            let (duration, drops) = breaking();
            Attempt::builder()
                .target(target)
                .started(now)
                .duration(duration)
                .drops(drops)
                .next_chips(now)
                .build()
        });
        let elapsed = now.saturating_sub(attempt.started);
        if elapsed >= attempt.duration {
            return Damage::Complete(attempt.drops);
        }
        let chips = now >= attempt.next_chips;
        if chips {
            attempt.next_chips = now + Self::CHIP_INTERVAL;
        }
        Damage::InProgress(elapsed.div_duration_f64(attempt.duration), chips)
    }
}
