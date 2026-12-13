//! Additional stills collected after the timed route, including a reference plant in each frame.
use bevy::prelude::*;

use voxel_player::{Look, PhysicsPos, Player};
use voxel_world::{Generator, ReadVoxels, VoxelReader};
use voxel_worldgen::TerrainGenerator;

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
    // Reference plants were sampled again after grouping land columns into patches.
    pub(super) const VIEWS: [Self; 2] = [
        Self {
            plant: Plant::Fern,
            camera: IVec2::new(-1397, -1021),
            focus: IVec2::new(-1394, -1018),
        },
        Self {
            plant: Plant::Reed,
            camera: IVec2::new(-1389, -1026),
            focus: IVec2::new(-1391, -1029),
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

    /// Species now share a single block and are distinguished by a state property.
    fn species(&self) -> &'static str {
        match self.plant {
            Plant::Fern => "Fern",
            Plant::Reed => "Reed",
        }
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
        let observed = voxels
            .view()
            .block(cell)
            .filter(|&id| {
                Some(&registry.block_of(id).name)
                    == terrain.config().blocks.flora.as_ref()
            })
            .and_then(|id| registry.property(id, "source_sprite"));
        if observed != Some(view.species()) {
            tracing::error!(
                "Invalid {} reference at {}: found {:?}",
                view.label(),
                cell,
                observed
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

    /// Route names are lowercase but source species must keep the content pack's case.
    #[test]
    fn reference_species_match_the_pack() {
        let [fern, reed] = &Habitat::VIEWS;
        assert_eq!(fern.species(), "Fern");
        assert_eq!(reed.species(), "Reed");
    }
}
