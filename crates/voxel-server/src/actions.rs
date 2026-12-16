//! Server-side checks for reliable block interactions.

use crate::ServerPlayer;
use bevy::{ecs::system::SystemParam, prelude::*};
use std::time::Duration;
use typed_builder::TypedBuilder;
use voxel_block::{Aabb, BlockId, Face};
use voxel_physics::{Ray, RayHit, VoxelCollider};
use voxel_protocol::{ControlC2S, ControlS2C};
use voxel_world::{
    DroppedItem, PickTarget, Placement, ReadVoxels, Selection, VoxelWorld,
};

#[derive(TypedBuilder)]
pub struct MiningSession {
    // A committed edit at this cell also retires concurrent attempts by other players.
    pub(crate) cell: IVec3,
    // Distinguish the selected layer from the state id supplied on the wire.
    target: PickTarget,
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
}

impl ServerPlayer {
    /// A tall flower can be reached at its tip before its root cell center
    /// is in range. Keep the usual center check for ordinary blocks.
    fn reaches_for_mining(&self, cell: IVec3, pick: Selection<'_>) -> bool {
        // Use the bounds already resolved for this target, including any plant overhang.
        if pick.model.plant.is_none() {
            return self.reaches(cell);
        }
        let eye = self.eye() - cell.as_vec3();
        pick.bounds.iter().any(|bounds| {
            eye.distance_squared(eye.clamp(bounds.min, bounds.max))
                <= Self::REACH * Self::REACH
        })
    }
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
        // Identity and reach must refer to the same selectable model.
        let view = world.view();
        let pick = view.selection(cell)?;
        if pick.target.state() != state
            || !player.reaches_for_mining(cell, pick)
        {
            return None;
        }
        let registry = world.registry();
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
                .target(pick.target)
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
        // Consume a matching request before checking reach. A missing plant has
        // no bounds and must not leave a timer armed for a later replant.
        let Some(attempt) = player
            .mining
            .take_if(|a| a.cell == cell && a.target.state() == state)
        else {
            return false;
        };
        // Pickup can fill an empty selected slot during a mining attempt.
        let tool = player
            .inventory
            .stack(player.hotbar.into())
            .and_then(|s| self.items.0.get(s.item)?.tool);
        if tool != attempt.tool {
            return false;
        }
        let mut world = self.terrain.p0();
        let valid = |pick: Selection<'_>| {
            pick.target == attempt.target
                && player.reaches_for_mining(cell, pick)
        };
        if self.clock.elapsed().saturating_sub(attempt.started_at)
            < attempt
                .required_duration
                .saturating_sub(voxel_core::DayTime::TICK)
        {
            // An early finish is retryable only while the original target is still valid.
            if world.view().selection(cell).is_some_and(valid) {
                player.mining = Some(attempt);
            }
            return false;
        }
        // Recheck the actual layer and its reach in the same lookup as the world edit.
        let Ok(Some(harvested)) = world.mine_block_if(cell, valid) else {
            return false;
        };
        let registry = world.registry();
        // Resolve the species from the authoritative pre-break state.
        if attempt.harvests
            && let Some(item) = self.items.0.block_drop(harvested)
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

    /// Use the same main-hand priority as the client and consume only the
    /// slot that supplied a successfully committed placement.
    fn place(
        &mut self,
        player: &mut ServerPlayer,
        target: IVec3,
        clicked: (u8, [f32; 3]),
        state: BlockId,
        bodies: Vec<Aabb>,
    ) -> Option<IVec3> {
        let (slot, block) =
            [usize::from(player.hotbar), voxel_inventory::OFFHAND]
                .into_iter()
                .find_map(|slot| {
                    let held = player.inventory.stack(slot)?;
                    Some((slot, self.items.0.get(held.item)?.block?))
                })?;
        let placement = self.placement(player, target, clicked, block)?;
        // An exact comparison rejects forged species, lit/open states, axes,
        // slab halves and wall mounts before the transaction touches the world.
        if placement.state != state {
            return None;
        }
        // Extend the original allocation in place. The edit can reshape connected
        // neighbors, so test every final shape before spending the stack.
        let mut occupied = bodies;
        occupied.extend(self.terrain.p1().iter().map(DroppedItem::bounds));
        let committed = self
            .terrain
            .p0()
            .place_if(placement, |at, block| {
                block.collision.iter().all(|shape| {
                    let bounds = shape.translated(at.as_vec3());
                    occupied.iter().all(|body| !bounds.intersects(body))
                })
            })
            .ok()?;
        if !committed {
            return None;
        }
        player.inventory.take_one(slot);
        player.mining = None;
        Some(placement.cell)
    }

    /// Recast the ray from the authoritative eye. Neither the client's hit
    /// point nor its proposed state determines the supported pose.
    fn placement(
        &mut self,
        player: &ServerPlayer,
        target: IVec3,
        clicked: (u8, [f32; 3]),
        block: voxel_assets::BlockItem,
    ) -> Option<Placement> {
        let (face, look) = clicked;
        let face = *Face::ALL.get(usize::from(face))?;
        let direction = Vec3::from_array(look).try_normalize()?;
        let world = self.terrain.p0();
        let view = world.view();
        let registry = world.registry();
        let target_id = view.block(target)?;
        let plant = registry.state(target_id).plant.is_some();
        if !plant && !player.reaches(target) {
            return None;
        }
        let eye = player.eye();
        let collider = VoxelCollider::new(&view);
        let hit = if registry.placement_target(target_id) && !plant {
            // Air and fluids cannot supply a selectable side. Keep the direct
            // replacement path but never let it manufacture a side hit or upper slab.
            let point = target.as_vec3() + Vec3::splat(0.5);
            let toward = point - eye;
            if face != Face::Up
                || collider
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
            RayHit {
                cell: target,
                face,
                point,
            }
        } else {
            let hit = collider.raycast(
                Ray {
                    origin: eye,
                    dir: direction,
                },
                ServerPlayer::REACH,
            )?;
            if hit.cell != target || hit.face != face {
                return None;
            }
            hit
        };
        // The last accepted yaw remains well-defined even for a vertical sight ray.
        let horizontal = Quat::from_rotation_y(player.yaw) * Vec3::NEG_Z;
        let placement = view.placement(block, hit, direction, horizontal)?;
        (placement.cell == target || player.reaches(placement.cell))
            .then_some(placement)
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
        bodies: Vec<Aabb>,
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
