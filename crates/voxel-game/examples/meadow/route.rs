//! Defines the fixed seed, coverage checks and camera movement shared by both measurement modes.
use std::collections::BTreeMap;

use bevy::prelude::*;

use voxel_player::{LocalPlayer, Look, PhysicsPos};
use voxel_scene::StreamingQueues;
use voxel_world::{Generator, ReadVoxels, StreamingStats, VoxelReader};
use voxel_worldgen::{Biome, WaterBody};

use super::habitat::Habitat;

/// Drives identical player poses independently of the machine's render rate.
/// Starts at spawn and defers sampling until the unmeasured trip to the transect.
#[derive(Default, Resource)]
pub(super) struct Route {
    pub(super) frame: u32,
    path: Option<Transect>,
}

/// Static ground samples used to interpolate the fixed camera walk.
struct Transect([f32; Self::COLUMNS]);

impl Transect {
    const COLUMNS: usize = (Route::RIVER_X - Route::START_X + 1) as usize;

    /// Reads each column once before collecting movement frames.
    fn sample(mut height: impl FnMut(i32) -> i32) -> Self {
        Self(std::array::from_fn(|offset| {
            height(Route::START_X + offset as i32) as f32
        }))
    }

    /// Interpolates the cached camera height up to the last dry column before the river.
    #[expect(
        clippy::cast_sign_loss,
        clippy::indexing_slicing,
        reason = "unsigned progress is clamped and leaves one following height sample"
    )]
    fn feet(&self, progress: u32) -> Vec3 {
        let frames = Route::END - Route::WALK;
        let moved = progress.min(frames) as f32 * (Self::COLUMNS - 2) as f32
            / frames as f32;
        let index = moved.floor() as usize;
        Vec3::new(
            Route::START_X as f32 + 0.5 + moved,
            self.0[index].lerp(self.0[index + 1], moved.fract()) + 1.,
            Route::Z as f32 + 0.5,
        )
    }
}

impl Route {
    pub(super) const SEED: i32 = 20_261_128;
    // Regional forest edge with a dry approach to the crossing.
    // Keep the same 50-block plains-to-forest river transect under the new habitats.
    const START_X: i32 = -1138;
    const Z: i32 = -1107;
    const RIVER_X: i32 = -1088;
    const ENTER: u32 = 302;
    const WALK: u32 = 430;
    pub(super) const END: u32 = Self::WALK + 300;

    const ROUTE_SHOTS: [(u32, &'static str); 3] =
        [(458, "plains"), (676, "forest-edge"), (726, "riverbank")];
    pub(super) const SHOTS: usize =
        Self::ROUTE_SHOTS.len() + Habitat::VIEWS.len();

    /// Names each picture once, after post-route teleports have settled.
    pub(super) fn snapshot(frame: u32) -> Option<&'static str> {
        if let Some((view, Habitat::CAPTURE)) = Habitat::at(frame) {
            return Some(view.label());
        }
        Self::ROUTE_SHOTS
            .iter()
            .find(|(capture, _)| *capture == frame)
            .map(|&(_, name)| name)
    }

    /// Names each rendered phase one interval later so the first sample covers the first pose.
    pub(super) fn sample(frame: u32) -> Option<&'static str> {
        match frame {
            122..=301 => Some("spawn"),
            frame if (Self::WALK + 2..=Self::END + 1).contains(&frame) => {
                Some("travel")
            },
            _ => None,
        }
    }

    /// Checks the actual streamed groundcover in a 51 by 25 strip centered on the transect.
    pub(super) fn survey(
        terrain: Res<'_, Generator>,
        voxels: VoxelReader<'_, '_>,
    ) {
        let mut counts = BTreeMap::new();
        let view = voxels.view();
        let registry = voxels.registry();
        let Some(cover) = registry.tag(
            &"horizon:ground_cover"
                .parse()
                .expect("valid ground cover tag"),
        ) else {
            tracing::warn!("Meadow route survey needs the ground cover tag");
            return;
        };
        for x in Route::START_X..=Route::RIVER_X {
            for z in Route::Z - 12..=Route::Z + 12 {
                let ground = terrain.0.surface_height(x, z);
                let cell = IVec3::new(x, ground + 1, z);
                if let Some(id) = view.block(cell)
                    && registry.has_tag(id, cover)
                {
                    *counts
                        .entry(&registry.block_of(id).name)
                        .or_insert(0_usize) += 1;
                }
            }
        }
        let counts = counts
            .into_iter()
            .map(|(name, count)| format!("{name}={count}"))
            .collect::<Vec<_>>()
            .join(", ");
        tracing::info!("Meadow route survey found {counts}");
    }

    /// Waits for settled geometry at the spawn and after the one-time move to the route.
    pub(super) fn advance(
        mut route: ResMut<'_, Self>,
        stats: Res<'_, StreamingStats>,
        queues: StreamingQueues<'_, '_>,
        generator: Res<'_, Generator>,
        mut player: Single<
            '_,
            '_,
            (&mut PhysicsPos, &mut Look),
            With<LocalPlayer>,
        >,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if !stats.initial_done {
            return;
        }
        if (matches!(route.frame, 5 | 310)
            || matches!(Habitat::at(route.frame), Some((_, 8))))
            && (queues.generation() != (0, 0) || queues.mesh() != (0, 0))
        {
            return;
        }
        route.frame += 1;
        let (position, look) = &mut *player;
        if route.frame < Self::ENTER {
            look.yaw = std::f32::consts::PI;
            look.pitch = -0.15;
            return;
        }
        let terrain = &generator.0;
        if route.frame == Self::ENTER {
            if terrain.config().blocks.flora.is_none() {
                tracing::error!(
                    "Meadow benchmark requires a pack with habitat vegetation enabled"
                );
                exit.write(AppExit::error());
                return;
            }
            let river = terrain.surface_at(Self::RIVER_X, Self::Z);
            if terrain.config().seed != Self::SEED
                || terrain.biome(Self::START_X, Self::Z) != Biome::Plains
                || terrain.biome(Self::START_X + 40, Self::Z)
                    != Biome::MixedForest
                || !matches!(river.water, Some((WaterBody::River, level)) if level > river.ground)
            {
                tracing::error!(
                    "Meadow reference route no longer reaches its forest edge and open river"
                );
                exit.write(AppExit::error());
                return;
            }
        }
        if let Some((view, _)) = Habitat::at(route.frame) {
            view.pose(terrain, position, look);
            return;
        }
        // Stop one cell short of entering the river. Interpolate the surface along the transect.
        let progress = route
            .frame
            .saturating_sub(Self::WALK)
            .min(Self::END - Self::WALK);
        // The first visit is the unmeasured teleport, before the moving phase.
        let path = route.path.get_or_insert_with(|| {
            Transect::sample(|x| terrain.surface_height(x, Self::Z))
        });
        let feet = path.feet(progress);
        position.prev = feet;
        position.curr = feet;
        // Look back across the clearing at the forest edge, then face the river again.
        let glance = (1. - ((progress as f32 - 246.) / 45.).abs()).max(0.);
        look.yaw = -std::f32::consts::FRAC_PI_2 - glance * std::f32::consts::PI;
        look.pitch = -0.24;
    }
}

#[cfg(test)]
mod tests {
    use super::Route;

    /// Every fixed pose is captured once, and closeups can never enter the timing samples.
    #[test]
    fn snapshots_cover_the_route_and_both_reference_habitats() {
        let shots = (0..=1_000)
            .filter_map(|frame| {
                Route::snapshot(frame).map(|name| (frame, name))
            })
            .collect::<Vec<_>>();
        assert_eq!(shots.len(), Route::SHOTS);
        assert_eq!(
            shots.iter().map(|(_, name)| *name).collect::<Vec<_>>(),
            ["plains", "forest-edge", "riverbank", "fern", "reed"]
        );
        assert!(
            shots
                .iter()
                .skip(3)
                .all(|&(frame, _)| Route::sample(frame).is_none())
        );
    }

    /// Ensures all intervals including the final walking frame reach exactly one measured phase.
    #[test]
    fn measures_only_180_settled_spawn_and_300_travel_intervals() {
        let mut spawn = Vec::new();
        let mut travel = Vec::new();
        for frame in 0..=Route::END + 2 {
            match Route::sample(frame) {
                Some("spawn") => spawn.push(frame),
                Some("travel") => travel.push(frame),
                phase => assert_eq!(phase, None),
            }
        }
        assert_eq!(spawn, (122..=301).collect::<Vec<_>>());
        assert_eq!(travel, (432..=731).collect::<Vec<_>>());
    }

    /// A complete walk interpolates its original poses with one sample per unique column.
    #[test]
    fn travel_samples_the_height_profile_once() {
        let mut sampled = Vec::new();
        let height = |x: i32| (x % 7) * (x % 11);
        let path = super::Transect::sample(|x| {
            sampled.push(x);
            height(x)
        });
        assert_eq!(
            sampled,
            (Route::START_X..=Route::RIVER_X).collect::<Vec<_>>()
        );
        for progress in 0..=Route::END - Route::WALK {
            let moved = progress as f32
                * (Route::RIVER_X - Route::START_X - 1) as f32
                / (Route::END - Route::WALK) as f32;
            let x = Route::START_X + moved.floor() as i32;
            let a = height(x) as f32;
            let b = height(x + 1) as f32;
            let feet = path.feet(progress);
            assert!(
                (feet.y - (a + (b - a) * moved.fract() + 1.)).abs() < 0.00001
            );
            assert!(
                (feet.x - (Route::START_X as f32 + 0.5 + moved)).abs()
                    < 0.00001
            );
        }
    }
}
