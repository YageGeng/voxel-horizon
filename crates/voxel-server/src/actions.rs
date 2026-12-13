//! Server-side checks for reliable block interactions.

use crate::ServerPlayer;
use bevy::{ecs::system::SystemParam, prelude::*};
use std::time::Duration;
use typed_builder::TypedBuilder;
use voxel_block::{Aabb, BlockId, Face, TagId};
use voxel_physics::{Ray, VoxelCollider};
use voxel_protocol::{ControlC2S, ControlS2C};
use voxel_world::{DroppedItem, ReadVoxels, VoxelWorld};

#[derive(TypedBuilder)]
pub struct MiningSession {
    cell: IVec3,
    expected_state: BlockId,
    started_at: Duration,
    #[builder(default)]
    tool: Option<voxel_assets::Tool>,
    harvests: bool,
    required_duration: Duration,
}

type TerrainAccess<'w, 's> =
    ParamSet<'w, 's, (VoxelWorld<'w, 's>, Query<'w, 's, &'static DroppedItem>)>;

#[derive(SystemParam, TypedBuilder)]
pub(crate) struct BlockActions<'w, 's> {
    pub(crate) items: Res<'w, voxel_assets::Items>,
    commands: Commands<'w, 's>,
    terrain: TerrainAccess<'w, 's>,
    clock: Res<'w, Time<Fixed>>,
    replaceable: Local<'s, Option<Option<TagId>>>,
}

impl BlockActions<'_, '_> {
    /// Shares terrain access with container actions in reliable delivery order.
    pub(crate) fn world(&mut self) -> VoxelWorld<'_, '_> {
        self.terrain.p0()
    }

    /// Measures mining time and harvest eligibility from server-owned equipment.
    fn start(
        &mut self,
        player: &ServerPlayer,
        cell: IVec3,
        state: BlockId,
    ) -> Option<MiningSession> {
        let world = self.terrain.p0();
        if !player.reaches(cell)
            || state == BlockId::AIR
            || world.block(cell) != Some(state)
        {
            return None;
        }
        let registry = world.registry();
        // Fluids and other states without a selection shape cannot be mining targets.
        if registry.state(state).selection.is_empty() {
            return None;
        }
        let tool = player
            .inventory
            .stack(player.hotbar.into())
            .and_then(|stack| self.items.0.get(stack.item)?.tool);
        let (required_duration, harvests) =
            voxel_assets::Tool::breaking(registry, state, tool);
        // The hardness type excludes negative and infinite values. Its duration saturates
        // for blocks whose mining time cannot be represented by the simulation clock.
        if required_duration == Duration::MAX {
            return None;
        }
        Some(
            MiningSession::builder()
                .cell(cell)
                .expected_state(state)
                .started_at(self.clock.elapsed())
                .tool(tool)
                .harvests(harvests)
                .required_duration(required_duration)
                .build(),
        )
    }

    /// Validates uninterrupted server time, reach and the current block before committing.
    fn finish(
        &mut self,
        player: &mut ServerPlayer,
        cell: IVec3,
        state: BlockId,
    ) -> bool {
        let Some(attempt) = &player.mining else {
            return false;
        };
        if attempt.cell != cell
            || attempt.expected_state != state
            || !player.reaches(cell)
        {
            return false;
        }
        let mut world = self.terrain.p0();
        // Pickup can fill an empty selected slot during a mining attempt.
        let tool = player
            .inventory
            .stack(player.hotbar.into())
            .and_then(|s| self.items.0.get(s.item)?.tool);
        if tool != attempt.tool || world.block(cell) != Some(state) {
            player.mining = None;
            return false;
        }
        if self.clock.elapsed().saturating_sub(attempt.started_at)
            < attempt
                .required_duration
                .saturating_sub(Duration::from_millis(50))
        {
            return false;
        }
        let harvests = attempt.harvests;
        player.mining = None;
        if world.set_block(cell, BlockId::AIR).is_err() {
            return false;
        }
        let registry = world.registry();
        // Resolve the species from the authoritative pre-break state.
        if harvests
            && let Some(item) = self.items.0.block_drop(state)
            && let Some(drop) = DroppedItem::mined(item, cell, Face::Up)
        {
            drop.spawn(&mut self.commands);
        }
        // Contact-break plants do not wear the selected tool.
        if tool.is_some()
            && registry.block_of(state).hardness != voxel_block::Hardness::ZERO
        {
            player.inventory.wear(player.hotbar.into(), 1);
        }
        true
    }

    /// Resolves a placement and tests the final connected shapes against active bodies and stacks.
    fn place(
        &mut self,
        player: &ServerPlayer,
        target: IVec3,
        clicked: (u8, [f32; 3]),
        state: BlockId,
        bodies: impl Iterator<Item = Aabb>,
    ) -> Option<IVec3> {
        let cell = self.placement_cell(player, target, clicked, state)?;
        self.commit_placement(cell, state, bodies)
    }

    /// Resolves the claimed attachment face and validates replacement and reach.
    fn placement_cell(
        &mut self,
        player: &ServerPlayer,
        target: IVec3,
        clicked: (u8, [f32; 3]),
        state: BlockId,
    ) -> Option<IVec3> {
        let (face, look) = clicked;
        let face = Face::ALL.get(usize::from(face))?;
        if !player.reaches(target) || state == BlockId::AIR {
            return None;
        }
        let world = self.terrain.p0();
        let registry = world.registry();
        // Matching just the kind would let a client place any plant using one grass stack.
        let held = player.inventory.stack(player.hotbar.into())?;
        let block = self.items.0.get(held.item)?.block?;
        if usize::from(state.0) >= registry.state_count()
            || !block.allows(registry, state)
        {
            return None;
        }
        let tag = *self.replaceable.get_or_insert_with(|| {
            "horizon:replaceable"
                .parse()
                .ok()
                .and_then(|name| registry.tag(&name))
        });
        let replaceable = |id| {
            id == BlockId::AIR
                || tag.is_some_and(|tag| registry.has_tag(id, tag))
        };
        let replace_target = replaceable(world.block(target)?);
        let eye = player.eye();
        let toward = target.as_vec3() + Vec3::splat(0.5) - eye;
        // An air/plant placement needs a clear segment. A solid attachment additionally
        // needs the claimed face to be the first selectable face on the client's aim ray.
        let view = world.view();
        let collider = VoxelCollider::new(&view);
        if replace_target {
            if collider
                .raycast(
                    Ray {
                        origin: eye,
                        dir: toward,
                    },
                    toward.length(),
                )
                .is_some_and(|hit| hit.cell != target)
            {
                return None;
            }
        } else {
            let direction = Vec3::from_array(look).try_normalize()?;
            let hit = collider.raycast(
                Ray {
                    origin: eye,
                    dir: direction,
                },
                ServerPlayer::REACH,
            )?;
            if hit.cell != target || hit.face != *face {
                return None;
            }
        }
        let cell = if replace_target {
            target
        } else {
            target.checked_add(face.normal())?
        };
        let previous = world.block(cell)?;
        if previous == state || !replaceable(previous) || !player.reaches(cell)
        {
            return None;
        }
        Some(cell)
    }

    /// Rejects occupied collision shapes before committing the authoritative edit.
    fn commit_placement(
        &mut self,
        cell: IVec3,
        state: BlockId,
        bodies: impl Iterator<Item = Aabb>,
    ) -> Option<IVec3> {
        let occupied: Vec<_> = bodies
            .chain(self.terrain.p1().iter().map(DroppedItem::bounds))
            .collect();
        let mut world = self.terrain.p0();
        let previous = world
            .set_block_if(cell, state, |at, block| {
                block.collision.iter().all(|shape| {
                    let bounds = shape.translated(at.as_vec3());
                    occupied.iter().all(|body| !bounds.intersects(body))
                })
            })
            .ok()?;
        // Connected shapes can resolve back to the prior state without placing anything.
        (world.block(cell) != Some(previous)).then_some(cell)
    }

    /// Transfers ownership only after a thrown stack has a clear launch position.
    pub(crate) fn throw(
        &mut self,
        player: &mut ServerPlayer,
        all: bool,
    ) -> bool {
        use voxel_inventory::TransferAmount;
        let slot = usize::from(player.hotbar);
        let Some(stack) = player.inventory.stack(slot) else {
            return false;
        };
        let amount = if all {
            TransferAmount::Stack
        } else {
            TransferAmount::One
        };
        let world = self.terrain.p0();
        let Some(drop) = DroppedItem::thrown(
            amount.portion(stack),
            player.eye() - Vec3::Y * 0.2,
            player.facing(),
            &world.view(),
        ) else {
            return false;
        };
        player.inventory.take(slot, amount);
        player.mining = None;
        drop.spawn(&mut self.commands);
        true
    }

    /// Applies a reliable interaction and returns the resolved cell for its acknowledgement.
    pub(crate) fn apply(
        &mut self,
        player: &mut ServerPlayer,
        message: ControlC2S,
        bodies: impl Iterator<Item = Aabb>,
    ) -> Option<ControlS2C> {
        let (cell, accepted) = match message {
            ControlC2S::StartMining {
                cell,
                expected_state,
                tool_slot,
            } => {
                player.mining = if tool_slot == player.hotbar {
                    self.start(player, cell.into(), BlockId(expected_state))
                } else {
                    None
                };
                (cell, player.mining.is_some())
            },
            ControlC2S::CancelMining => {
                player.mining = None;
                return None;
            },
            ControlC2S::FinishMining {
                cell,
                expected_state,
            } => (
                cell,
                self.finish(player, cell.into(), BlockId(expected_state)),
            ),
            ControlC2S::PlaceBlock {
                target_cell,
                face,
                block_state,
                look_dir,
                ..
            } => {
                let placed = self.place(
                    player,
                    target_cell.into(),
                    (face, look_dir),
                    BlockId(block_state),
                    bodies,
                );
                if placed.is_some() {
                    player.inventory.take_one(player.hotbar.into());
                    player.mining = None;
                }
                (
                    placed.map_or(target_cell, |cell| cell.to_array()),
                    placed.is_some(),
                )
            },
            _ => return None,
        };
        Some(ControlS2C::BlockActionAck { cell, accepted })
    }
}
