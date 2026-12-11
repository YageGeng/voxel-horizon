//! Places the initial empty chest once, through the normal block editing transaction.
use bevy::prelude::*;
use typed_builder::TypedBuilder;
use voxel_assets::Blocks;
use voxel_block::{BlockId, Face, TagId};
use voxel_world::{Generator, ReadVoxels, VoxelWorld, WorldSave};

use super::SpawnSite;
use crate::{LocalPlayer, PhysicsPos};

/// Finite, generation-order-independent list of candidate sites near the spawn column.
#[derive(Resource, TypedBuilder)]
pub(crate) struct StarterChest {
    block: u16,
    spawn: IVec3,
    #[builder(default)]
    ground_cover: Option<TagId>,
    sites: std::iter::Peekable<std::array::IntoIter<IVec3, 8>>,
}

impl StarterChest {
    /// Computes candidate ground heights once per world, before waiting for their chunks to load.
    pub(crate) fn prepare(
        mut commands: Commands<'_, '_>,
        blocks: Res<'_, Blocks>,
        site: Res<'_, SpawnSite>,
        generator: Res<'_, Generator>,
        mut save: Option<ResMut<'_, WorldSave>>,
    ) {
        if let Some(save) = &mut save {
            // A recorded spawn with no pending chest means the site was already processed.
            if save.level().spawn.is_some() && !save.level().starter_chest {
                return;
            }
            save.set_spawn(site.0);
        }
        let Some(block) = blocks
            .0
            .block_by_name("horizon:chest")
            .filter(|&kind| blocks.0.is_chest(blocks.0.default_state(kind)))
        else {
            tracing::debug!(
                "skipping starter chest because the pack has no horizon:chest storage block"
            );
            if let Some(save) = &mut save {
                save.set_starter_chest(false);
            }
            return;
        };
        if let Some(save) = &mut save {
            save.set_starter_chest(true);
        }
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
        .map(|(dx, dz)| {
            let (x, z) = (site.0.x + dx, site.0.z + dz);
            IVec3::new(x, generator.0.surface_height(x, z) + 1, z)
        });
        let ground_cover = "horizon:ground_cover"
            .parse()
            .ok()
            .and_then(|tag| blocks.0.tag(&tag));
        tracing::debug!(
            "starter chest waiting for loaded terrain near {}",
            site.0
        );
        commands.insert_resource(
            Self::builder()
                .block(block)
                .spawn(site.0)
                .ground_cover(ground_cover)
                .sites(sites.into_iter().peekable())
                .build(),
        );
    }

    /// Discards pending sites and an unspawned returning player when the player leaves
    /// the session before terrain is ready.
    pub(crate) fn clear(mut commands: Commands<'_, '_>) {
        commands.remove_resource::<Self>();
        commands.remove_resource::<SpawnSite>();
        commands.remove_resource::<crate::save::SavedPlayer>();
    }

    /// Waits at the first unknown site so streaming order cannot change the selected position.
    pub(crate) fn place(
        mut commands: Commands<'_, '_>,
        mut starter: ResMut<'_, Self>,
        players: Query<'_, '_, &PhysicsPos, With<LocalPlayer>>,
        mut world: VoxelWorld<'_, '_>,
        mut save: Option<ResMut<'_, WorldSave>>,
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
            let registry = world.registry();
            let support = registry.state(ground);
            // Clear only dry ground cover at the chosen site. Water is also replaceable during
            // normal building, but the starter chest must never drain a shoreline cell.
            let clear = block == BlockId::AIR
                || starter
                    .ground_cover
                    .is_some_and(|tag| registry.has_tag(block, tag));
            if support.solid
                && support.occludes.get(Face::Up.index()) == Some(&true)
                && clear
                && above == BlockId::AIR
            {
                let look = (cell - starter.spawn).with_y(0).as_vec3();
                let state =
                    registry.placement_state(starter.block, Face::Up, look);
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
                        if let Some(save) = &mut save {
                            save.set_starter_chest(false);
                        }
                        commands.remove_resource::<Self>();
                        return;
                    },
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
        if let Some(save) = &mut save {
            save.set_starter_chest(false);
        }
        commands.remove_resource::<Self>();
    }
}
