//! Additional stills collected after the timed route, including a reference plant in each frame.
use bevy::prelude::*;
use voxel_block::{BlockId, ResourceLocation};
use voxel_player::{Look, PhysicsPos, Player};
use voxel_world::{Generator, ReadVoxels, VoxelReader};
use voxel_worldgen::{HabitatBlocks, TerrainGenerator};

use super::route::Route;

#[derive(Clone, Copy)]
enum Plant {
    Fern,
    Reed,
}

/// A fixed ground-level camera aimed at one plant from the reference seed.
pub(super) struct Habitat {
    plant: Plant,
    camera: IVec2,
    focus: IVec2,
}

impl Habitat {
    pub(super) const VIEWS: [Self; 2] = [
        Self {
            plant: Plant::Fern,
            camera: IVec2::new(512, 2614),
            focus: IVec2::new(515, 2617),
        },
        Self {
            plant: Plant::Reed,
            camera: IVec2::new(561, 2618),
            focus: IVec2::new(559, 2615),
        },
    ];
    pub(super) const HOLD: u32 = 60;
    pub(super) const CAPTURE: u32 = 48;

    /// Yields a post-route view and its local frame number, leaving the measured frames untouched.
    pub(super) fn at(frame: u32) -> Option<(&'static Self, u32)> {
        let local = frame.checked_sub(Route::END + 2)?;
        Some((
            Self::VIEWS.get((local / Self::HOLD) as usize)?,
            local % Self::HOLD,
        ))
    }

    /// Keeps output filenames stable when a pack changes the block assigned to a habitat.
    pub(super) fn label(&self) -> &'static str {
        match self.plant {
            Plant::Fern => "fern",
            Plant::Reed => "reed",
        }
    }

    /// Resolves the full configured block name; a pack without habitats or this plant has none.
    fn expected<'a>(
        &self,
        roles: Option<&'a HabitatBlocks>,
        air: &'a ResourceLocation,
    ) -> Option<&'a ResourceLocation> {
        let roles = roles?;
        let name = match self.plant {
            Plant::Fern => &roles.fern,
            Plant::Reed => &roles.reed,
        };
        (name != air).then_some(name)
    }

    /// Stands the player on the sampled surface and points the camera at the reference plant.
    pub(super) fn pose(
        &self,
        terrain: &TerrainGenerator,
        position: &mut PhysicsPos,
        look: &mut Look,
    ) {
        let feet = |point: IVec2| {
            Vec3::new(
                point.x as f32 + 0.5,
                terrain.surface_height(point.x, point.y) as f32 + 1.,
                point.y as f32 + 0.5,
            )
        };
        let stand = feet(self.camera);
        position.curr = stand;
        position.prev = stand;
        let delta = feet(self.focus) + Vec3::Y * 0.55
            - (stand + Vec3::Y * Player::EYE_HEIGHT);
        look.yaw = (-delta.x).atan2(-delta.z);
        look.pitch = delta.y.atan2(Vec2::new(delta.x, delta.z).length());
    }

    /// Requires a loaded reference cell containing the block declared by the selected pack.
    pub(super) fn verify(
        route: Res<'_, Route>,
        terrain: Res<'_, Generator>,
        voxels: VoxelReader<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let Some((view, Self::CAPTURE)) = Self::at(route.frame) else {
            return;
        };
        let p = view.focus;
        let cell = IVec3::new(p.x, terrain.0.surface_height(p.x, p.y) + 1, p.y);
        let registry = voxels.registry();
        let expected = view.expected(
            terrain.0.config().habitats.as_ref(),
            &registry.block_of(BlockId::AIR).name,
        );
        let observed = voxels
            .view()
            .block(cell)
            .map(|id| &registry.block_of(id).name);
        if expected.is_none() || observed != expected {
            tracing::error!(
                "Invalid {} reference at {}: expected {:?}, found {:?}",
                view.label(),
                cell,
                expected.map(ToString::to_string),
                observed.map(ToString::to_string),
            );
            exit.write(AppExit::error());
        } else {
            tracing::info!("Verified {} reference at {}", view.label(), cell);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reference must identify the configured namespaced plant.
    #[test]
    fn reference_ids_require_the_selected_pack_and_full_block_name() {
        let air: ResourceLocation = "air".parse().unwrap();
        let other: ResourceLocation = "other:wet_reed".parse().unwrap();
        let roles = HabitatBlocks::builder()
            .tall_grass("tall_grass".parse().unwrap())
            .flower("poppy".parse().unwrap())
            .fern("plants:wood_fern".parse().unwrap())
            .reed("plants:wet_reed".parse().unwrap())
            .short_grass("short_grass".parse().unwrap())
            .seed_grass("seed_grass".parse().unwrap())
            .build();
        let [_, reed] = &Habitat::VIEWS;
        assert_eq!(reed.expected(Some(&roles), &air), Some(&roles.reed));
        assert_ne!(reed.expected(Some(&roles), &air), Some(&other));
        assert_eq!(reed.expected(None, &air), None);
        let mut without_reeds = roles;
        without_reeds.reed = air.clone();
        assert_eq!(reed.expected(Some(&without_reeds), &air), None);
    }
}
