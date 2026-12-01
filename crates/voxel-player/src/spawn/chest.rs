//! Places the initial empty chest once, through the normal block editing transaction.
use bevy::prelude::*;
use voxel_assets::{Blocks, Generator};
use voxel_block::{BlockId, Face};
use voxel_world::{ReadVoxels, VoxelWorld};

use crate::{PhysicsPos, Player};

/// Finite, generation-order-independent list of candidate sites near the spawn column.
#[derive(Resource)]
pub(crate) struct StarterChest {
    block: u16,
    sites: std::iter::Peekable<std::array::IntoIter<IVec3, 8>>,
}

impl StarterChest {
    /// Computes candidate ground heights once per world, before waiting for their chunks to load.
    pub(crate) fn prepare(
        mut commands: Commands<'_, '_>,
        blocks: Res<'_, Blocks>,
        generator: Res<'_, Generator>,
    ) {
        let Some(block) = blocks
            .0
            .block_by_name("horizon:chest")
            .filter(|&kind| blocks.0.is_chest(blocks.0.default_state(kind)))
        else {
            tracing::debug!(
                "skipping starter chest because the pack has no horizon:chest storage block"
            );
            return;
        };
        let sites = [
            (0, -3),
            (2, -2),
            (-2, -2),
            (3, 0),
            (-3, 0),
            (2, 2),
            (-2, 2),
            (0, 3),
        ]
        .map(|(x, z)| IVec3::new(x, generator.0.surface_height(x, z) + 1, z));
        commands.insert_resource(Self {
            block,
            sites: sites.into_iter().peekable(),
        });
    }

    /// Discards pending sites when the player leaves the session before terrain is ready.
    pub(crate) fn clear(mut commands: Commands<'_, '_>) {
        commands.remove_resource::<Self>();
    }

    /// Waits at the first unknown site so streaming order cannot change the selected position.
    pub(crate) fn place(
        mut commands: Commands<'_, '_>,
        mut starter: ResMut<'_, Self>,
        players: Query<'_, '_, &PhysicsPos, With<Player>>,
        mut world: VoxelWorld<'_, '_>,
    ) {
        let Ok(player) = players.single() else {
            return;
        };
        while let Some(&cell) = starter.sites.peek() {
            let (Some(ground), Some(block), Some(above)) = (
                world.block(cell - IVec3::Y),
                world.block(cell),
                world.block(cell + IVec3::Y),
            ) else {
                return;
            };
            let support = world.registry().state(ground);
            if support.solid
                && support.occludes.get(Face::Up.index()) == Some(&true)
                && block == BlockId::AIR
                && above == BlockId::AIR
            {
                let look = Vec3::new(cell.x as f32, 0., cell.z as f32);
                let state = world.registry().placement_state(
                    starter.block,
                    Face::Up,
                    look,
                );
                // Validate the player's actual body against every changed collision shape,
                // including neighboring blocks whose connections may change.
                let mut player_obstructs = false;
                let result =
                    world.set_block_if(cell, state, |pos, proposed| {
                        player_obstructs = player.overlaps_block(pos, proposed);
                        !player_obstructs
                    });
                match result {
                    Ok(_) => {
                        tracing::info!("placed starter chest at {}", cell);
                        commands.remove_resource::<Self>();
                        return;
                    }
                    Err(_) if player_obstructs => return,
                    Err(error) => tracing::debug!(
                        "starter chest site {} rejected: {}",
                        cell,
                        error
                    ),
                }
            }
            starter.sites.next();
        }
        tracing::info!(
            "no supported empty site for a chest near the spawn column"
        );
        commands.remove_resource::<Self>();
    }
}
