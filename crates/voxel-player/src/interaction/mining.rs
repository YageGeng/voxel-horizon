//! A read-only mining timer and the one world edit it requests on completion.

use bevy::{ecs::system::SystemParam, prelude::*};
use std::time::Duration;
use typed_builder::TypedBuilder;
use voxel_assets::{Items, Tool};
use voxel_block::{BlockId, Hardness};
use voxel_render::{CrackTarget, MiningCracks};
// The scene event stays available even when the particle plugin is absent.
use voxel_scene::MiningDebris;
use voxel_world::{
    DroppedItem, PickTarget, ReadVoxels, VoxelReader, VoxelWorld,
};

use super::{
    Clicks, CurrentAim, HeldBlock, RemoteActions, RemoteBlockAction, Target,
};
use crate::{HandSwing, HotbarSelection, Inventory, LocalPlayer};

/// Presentation outputs updated alongside eligible input, including taps with no damage stage.
#[derive(SystemParam)]
pub(crate) struct MiningFeedback<'w, 's> {
    cracks: ResMut<'w, MiningCracks>,
    swing: Single<'w, 's, &'static mut HandSwing, With<LocalPlayer>>,
}

/// The selected hotbar item; its tool, if any, sets how fast a block breaks and whether it
/// drops.
#[derive(SystemParam)]
pub(crate) struct MiningHand<'w, 's> {
    player: Single<
        'w,
        's,
        (&'static Inventory, &'static HotbarSelection),
        With<LocalPlayer>,
    >,
    items: Res<'w, Items>,
}

impl MiningHand<'_, '_> {
    /// The tool in hand; `None` for an empty hand and for items that are not tools.
    fn tool(&self) -> Option<Tool> {
        let (inventory, selection) = *self.player;
        let item = inventory.selected(selection)?;
        self.items.0.get(item)?.tool
    }
}

/// An eligible press stays armed between targets until released or interrupted by UI.
#[derive(Component, Default)]
pub(crate) struct Mining {
    armed: bool,
    /// Suppresses repeat finishes while the completed target still awaits its delta.
    completed: Option<(IVec3, PickTarget)>,
    attempt: Option<Attempt>,
}

/// Only a new target starts a fresh clock and resolves its mining duration and drop.
#[derive(TypedBuilder)]
struct Attempt {
    /// Cell, model layer and held tool. Switching tools restarts the clock; picking up a block
    /// into the empty held slot does not.
    target: (IVec3, PickTarget, Option<Tool>),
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
    owner: PickTarget,
    /// Whether the held item harvested the block when the attempt began.
    drops: bool,
}

impl MinedBlock {
    /// Rechecks reach, occlusion and state before removing the block, then spawns its item
    /// if it was harvested and wears the tool in hand if the block took time to break.
    pub(crate) fn commit(
        event: On<'_, '_, Self>,
        aim: CurrentAim<'_, '_>,
        mut held: HeldBlock<'_, '_>,
        mut world: VoxelWorld<'_, '_>,
        mut target: ResMut<'_, Target>,
        mut commands: Commands<'_, '_>,
    ) {
        let Some((hit, _)) = aim.pick(&world.view()) else {
            return;
        };
        if hit.cell != event.cell || hit.owner != event.owner {
            return;
        }
        // The fresh reach ray and the committed layer must both match the completed attempt.
        match world.mine_block_if(hit.cell, |pick| pick.target == event.owner) {
            Ok(Some(harvested)) => {
                // The outline system runs next; do not draw a removed model for one extra frame.
                target.0 = None;
                let registry = world.registry();
                let state = event.owner.state();
                let kind = registry.state(state).block;
                tracing::debug!(
                    "mined {} at {}{}",
                    registry.block(kind).name,
                    hit.cell,
                    if event.drops { "" } else { " without a drop" }
                );
                // Keep the mined species when its kind shares several sprite models.
                if event.drops
                    && let Some(drop) =
                        held.items.0.block_drop(harvested).and_then(|item| {
                            DroppedItem::mined(item, hit.cell, hit.face)
                        })
                {
                    drop.spawn(&mut commands);
                }
                // Blocks that break on contact, like grass, do not wear tools.
                if registry.block(kind).hardness != Hardness::ZERO {
                    held.wear_tool();
                }
                // A confirmed removal is independent of both drops and optional debris.
                commands.trigger(super::BlockCommitted::Break {
                    state,
                    cell: hit.cell,
                });
                commands.trigger(MiningDebris::Break {
                    // Debris belongs to the removed plant even though the host is still water.
                    state,
                    cell: hit.cell,
                });
            },
            Ok(None) => {},
            Err(err) => {
                tracing::debug!("mining at {} failed: {}", hit.cell, err)
            },
        }
    }
}

impl Mining {
    /// Withdraws a pending server attempt before dropping its local progress.
    fn cancel(&mut self, remote: &mut RemoteActions<'_>) {
        if self.attempt.take().is_some() && remote.remote.is_some() {
            remote.actions.write(RemoteBlockAction::CancelMining);
        }
    }

    /// Clears the world renderer's cracks after the player entity leaves.
    pub(crate) fn reset(mut cracks: ResMut<'_, MiningCracks>) {
        cracks.set_if_neq(MiningCracks::default());
    }

    /// Reads the current target and requests write access only by emitting a completed attempt.
    #[expect(
        clippy::too_many_arguments,
        reason = "the held tool needs its own read-only view: `HeldBlock` borrows the inventory mutably beside `Clicks`"
    )]
    pub(crate) fn update(
        mut mining: Single<'_, '_, &mut Self, With<LocalPlayer>>,
        mut feedback: MiningFeedback<'_, '_>,
        clicks: Clicks<'_, '_>,
        mut remote: RemoteActions<'_>,
        hand: MiningHand<'_, '_>,
        time: Res<'_, Time<Virtual>>,
        world: VoxelReader<'_, '_>,
        mut commands: Commands<'_, '_>,
    ) {
        let held = clicks.mouse.pressed(MouseButton::Left);
        let fresh = clicks.mouse.just_pressed(MouseButton::Left);
        if !clicks.active() {
            if mining.armed || feedback.swing.phase(time.elapsed()).is_some() {
                feedback.swing.cancel();
                mining.cancel(&mut remote);
                **mining = Self::default();
                Self::reset(feedback.cracks);
            }
            return;
        }
        if !(fresh || held && mining.armed) {
            if mining.armed {
                mining.cancel(&mut remote);
                **mining = Self::default();
                feedback.cracks.set_if_neq(MiningCracks::default());
            }
            return;
        }
        if fresh || clicks.target.0.is_some() {
            feedback.swing.strike(time.elapsed(), fresh);
        }
        // A complete subframe tap can harvest grass but cannot leave a crack on a harder block.
        if fresh {
            mining.completed = None;
            mining.cancel(&mut remote);
        }
        mining.armed = held;
        let tool = hand.tool();
        let view = world.view();
        let visible = clicks.target.0.and_then(|hit| {
            // Reuse the owner picked this frame. Only the wire needs the bare state id.
            let state = hit.owner.state();
            if mining.completed == Some((hit.cell, hit.owner)) {
                return None;
            }
            mining.completed = None;
            // A target or tool change closes the old server timer before starting its successor.
            if mining
                .attempt
                .as_ref()
                .is_none_or(|a| a.target != (hit.cell, hit.owner, tool))
            {
                mining.cancel(&mut remote);
                if remote.remote.is_some() {
                    remote.actions.write(RemoteBlockAction::StartMining {
                        cell: hit.cell,
                        expected: state,
                        slot: hand.player.1.index() as u8,
                    });
                }
            }
            match mining.advance(
                (hit.cell, hit.owner, tool),
                time.elapsed(),
                || Tool::breaking(world.registry(), state, tool),
            ) {
                Damage::InProgress(progress, chips) if held => {
                    if chips {
                        // A matching tool throws fine flakes off a hard face in
                        // addition to the larger fragments of a regular impact.
                        let blocks = world.registry();
                        if blocks.block_of(state).requires_tool
                            && tool.is_some_and(|t| {
                                blocks.has_tag(state, t.blocks)
                            })
                        {
                            commands.trigger(MiningDebris::Chips {
                                state,
                                point: hit.point,
                                away: hit.face.normal().as_vec3(),
                            });
                        }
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
                    // Completion consumes the timer. Clearing cracks below must not send a cancel.
                    mining.attempt = None;
                    if remote.remote.is_some() {
                        mining.completed = Some((hit.cell, hit.owner));
                        remote.actions.write(RemoteBlockAction::FinishMining {
                            cell: hit.cell,
                            expected: state,
                        });
                        return None;
                    }
                    commands.trigger(MinedBlock {
                        cell: hit.cell,
                        owner: hit.owner,
                        drops,
                    });
                    None
                },
            }
        });
        if visible.is_none() {
            mining.cancel(&mut remote);
        }
        feedback.cracks.set_if_neq(MiningCracks(visible));
    }

    /// Game time between rounds of chips while a block holds.
    const CHIP_INTERVAL: Duration = Duration::from_millis(200);

    /// Advances game-clock time independently of target acquisition, rendering and editing.
    fn advance(
        &mut self,
        target: (IVec3, PickTarget, Option<Tool>),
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
