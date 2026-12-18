//! Select a safe spawn from generated geometry before publishing player positions.
use crate::Generator;
use bevy::prelude::*;
use std::collections::HashMap;
use voxel_block::{BlockId, BlockRegistry, ViewMedium};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_physics::PlayerMotion;
use voxel_worldgen::{Biome, TerrainSurface};

impl Generator {
    /// Resolve a new world's spawn once. Callers retain the saved cell on later joins.
    pub fn spawn_cell(&self, blocks: &BlockRegistry) -> IVec3 {
        SpawnSearch {
            terrain: self,
            blocks,
            chunks: HashMap::new(),
        }
        .select()
    }
}

/// Reuses generated neighboring chunks while testing candidates against their actual geometry.
struct SpawnSearch<'a> {
    terrain: &'a Generator,
    blocks: &'a BlockRegistry,
    chunks: HashMap<ChunkPos, Chunk>,
}

impl SpawnSearch<'_> {
    /// Returns the final state, including trees crossing horizontal and vertical chunk boundaries.
    fn block(&mut self, cell: IVec3) -> BlockId {
        let (pos, local) = ChunkPos::from_world(cell);
        self.chunks
            .entry(pos)
            .or_insert_with(|| self.terrain.generate(pos))
            .get(local)
    }

    /// Confirms a dry supporting face underneath the player's unobstructed collision volume.
    fn dry_site(&mut self, x: i32, z: i32) -> Option<IVec3> {
        let surface = self.terrain.surface_at(x, z);
        let feet = IVec3::new(x, surface.ground + 1, z);
        if surface.water.is_some_and(|(_, level)| level >= feet.y) {
            return None;
        }
        let curr = feet.as_vec3() + Vec3::new(0.5, 0., 0.5);
        let body = PlayerMotion::body_at(curr);
        let below = feet - IVec3::Y;
        let support = self.block(below);
        // Probe just below the feet, using the same baked boxes as the physics sweep.
        let probe = body.translated(-0.01 * Vec3::Y);
        let state = self.blocks.state(support);
        if self.blocks.block_of(support).view_medium != ViewMedium::Air
            || !state.solid
            || !state.collision.iter().any(|shape| {
                probe.intersects(&shape.translated(below.as_vec3()))
            })
        {
            return None;
        }
        for cell in body.collision_cells() {
            let block = self.block(cell);
            if self.blocks.block_of(block).view_medium != ViewMedium::Air
                || self.blocks.state(block).collision.iter().any(|shape| {
                    body.intersects(&shape.translated(cell.as_vec3()))
                })
            {
                return None;
            }
        }
        Some(feet)
    }

    /// The initial camera faces negative Z. Reject a trunk or cliff directly in its path.
    fn clear_view(&mut self, feet: IVec3) -> bool {
        (0..=4).all(|distance| {
            self.block(feet + IVec3::Y - IVec3::Z * distance) == BlockId::AIR
        })
    }

    /// Check the most promising clearings against generated collision geometry.
    fn preferred_site(&mut self) -> Option<IVec3> {
        let ranked = SpawnSurvey::from(self.terrain).ranked_sites();
        for (_, _, x, z) in ranked.into_iter().take(12) {
            for (dx, dz) in [(0, 0), (2, 0), (-2, 0), (0, 2), (0, -2)] {
                if let Some(feet) = self.dry_site(x + dx, z + dz)
                    && self.clear_view(feet)
                {
                    return Some(feet);
                }
            }
        }
        None
    }

    /// Search nearby rings deterministically. Bound extra view checks even in dense forests.
    fn select(&mut self) -> IVec3 {
        // Custom flat worlds keep their near-origin spawn convention.
        if self.terrain.config().mountain_frequency != 0.
            && let Some(site) = self.preferred_site()
        {
            return site;
        }
        const RADIUS: i32 = 64;
        let mut fallback = None;
        for radius in 0..=RADIUS {
            for x in -radius..=radius {
                let z = radius - x.abs();
                for offset in
                    [-z, z].into_iter().take(if z == 0 { 1 } else { 2 })
                {
                    if let Some(feet) = self.dry_site(x, offset) {
                        if self.clear_view(feet) {
                            return feet;
                        }
                        fallback.get_or_insert(feet);
                    }
                }
            }
        }
        // On a long mountain face the first clear outlook may be across
        // several lattice cells. Prefer dry footing if every view is blocked.
        if let Some(feet) = fallback {
            return feet;
        }
        let surface = self.terrain.surface_at(0, 0);
        let height = surface
            .water
            .map_or(surface.ground, |(_, level)| surface.ground.max(level));
        // Even a pack requesting water above the world can only fill through the last valid cell.
        let feet_y =
            height.saturating_add(1).min(ChunkPos::MAX_Y * Chunk::SIZE);
        tracing::warn!(
            "no supported dry spawn within {RADIUS} blocks of the origin for seed {}; spawning above the origin at y={}",
            self.terrain.config().seed,
            feet_y
        );
        IVec3::new(0, feet_y, 0)
    }
}

/// A temporary grid for one spawn search. Candidate centers are 32 blocks
/// apart, leaving a 96-block resource survey margin within four erosion regions.
struct SpawnSurvey {
    cells: Vec<(TerrainSurface, Biome)>,
}

impl From<&Generator> for SpawnSurvey {
    /// Share each height and habitat probe across all overlapping neighborhoods.
    fn from(terrain: &Generator) -> Self {
        let axis = -Self::LIMIT..=Self::LIMIT;
        let cells = axis
            .clone()
            .flat_map(|z| {
                axis.clone().map(move |x| {
                    terrain.0.habitat_at(x * Self::STEP, z * Self::STEP)
                })
            })
            .collect();
        Self { cells }
    }
}

impl SpawnSurvey {
    const STEP: i32 = 16;
    const LIMIT: i32 = 31;
    const REACH: i32 = 6;

    /// Resolve a sampled grid point inside the search margin.
    fn at(&self, x: i32, z: i32) -> (TerrainSurface, Biome) {
        let index = (z + Self::LIMIT) * (2 * Self::LIMIT + 1) + x + Self::LIMIT;
        self.cells
            .get(index.cast_unsigned() as usize)
            .copied()
            .expect("bounded spawn survey")
    }

    /// Prefer broad dry clearings. A forest just outside the footprint is useful,
    /// whereas trees inside it make a poor starting site for construction.
    fn score(&self, x: i32, z: i32) -> Option<i32> {
        let (center, biome) = self.at(x, z);
        if center.water.is_some() {
            return None;
        }
        let (mut low, mut high) = (center.ground, center.ground);
        let mut water = Self::REACH + 2;
        let mut woods = Self::REACH + 2;
        let mut wooded_cells = 0;
        for dz in -Self::REACH..=Self::REACH {
            for dx in -Self::REACH..=Self::REACH {
                let (terrain, habitat) = self.at(x + dx, z + dz);
                let distance = dx.abs().max(dz.abs());
                let forest = matches!(
                    habitat,
                    Biome::Forest
                        | Biome::MixedForest
                        | Biome::Taiga
                        | Biome::Rainforest
                );
                if distance <= 1 {
                    if terrain.water.is_some() {
                        return None;
                    }
                    low = low.min(terrain.ground);
                    high = high.max(terrain.ground);
                    wooded_cells += i32::from(forest);
                }
                if terrain.water.is_some() {
                    water = water.min(distance);
                }
                if forest {
                    woods = woods.min(distance);
                }
            }
        }
        let habitat_cost = match biome {
            Biome::Plains => 0,
            Biome::Meadow | Biome::Savanna => 5,
            _ => 24,
        };
        // One block of relief costs about as much as walking another 64 blocks to water.
        Some(
            16 * (high - low)
                + 4 * water
                + 3 * woods
                + 4 * wooded_cells
                + habitat_cost,
        )
    }

    /// Sort ties by squared distance and coordinates, independently of worker order.
    fn ranked_sites(&self) -> Vec<(i32, i32, i32, i32)> {
        let extent = Self::LIMIT - Self::REACH;
        let axis = (-extent..=extent).step_by(2);
        let mut ranked = Vec::new();
        for z in axis.clone() {
            for x in axis.clone() {
                if let Some(cost) = self.score(x, z) {
                    ranked.push((
                        cost,
                        x * x + z * z,
                        x * Self::STEP,
                        z * Self::STEP,
                    ));
                }
            }
        }
        ranked.sort_unstable();
        ranked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_assets::ContentRules;

    /// Vary only the cached final cells at the actual spawn, keeping the ranked survey fixed.
    #[test]
    fn geology_spawn_ignores_clues_but_requires_support_and_air() {
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let blocks = rules.blocks.0.as_ref();
        let terrain =
            Generator::from_settings(&rules.worldgen, blocks, None).unwrap();
        let feet = terrain.spawn_cell(blocks);
        let mut search = SpawnSearch {
            terrain: &terrain,
            blocks,
            chunks: HashMap::new(),
        };
        let id = |name: &str| blocks.state_by_name(name).expect(name);
        let set = |search: &mut SpawnSearch<'_>, cell, state| {
            let (pos, local) = ChunkPos::from_world(cell);
            search
                .chunks
                .entry(pos)
                .or_insert_with(|| terrain.generate(pos))
                .set(local, state);
        };
        let ground = feet - IVec3::Y;
        let eye = feet + IVec3::Y;
        let nugget = id("ground_malachite_nugget");
        let loose = id("loose_slate");
        for floor in [
            "slate_raw",
            "limestone_gravel",
            "ore_malachite[host=marble]",
        ] {
            set(&mut search, ground, id(floor));
            for cover in [BlockId::AIR, nugget, loose] {
                set(&mut search, feet, cover);
                assert_eq!(
                    search.dry_site(feet.x, feet.z),
                    Some(feet),
                    "{floor}"
                );
                assert!(search.clear_view(feet));
                assert_eq!(search.select(), feet);
            }
        }
        // A selectable clue and a solid lower slab both lack a face at foot height.
        set(&mut search, feet, BlockId::AIR);
        for floor in [nugget, loose, id("stone_slab[half=bottom]")] {
            set(&mut search, ground, floor);
            assert_eq!(search.dry_site(feet.x, feet.z), None);
        }
        set(&mut search, ground, id("slate_raw"));
        for cell in [feet, eye] {
            for obstacle in [id("slate_raw"), id("water")] {
                set(&mut search, cell, obstacle);
                assert_eq!(search.dry_site(feet.x, feet.z), None);
            }
            set(&mut search, cell, BlockId::AIR);
        }
        // Non-colliding geometry is allowed at the feet, but eye level requires pure air.
        for distance in 0..=5 {
            let cell = eye - IVec3::Z * distance;
            set(&mut search, cell, nugget);
            assert_eq!(search.clear_view(feet), distance == 5);
            set(&mut search, cell, BlockId::AIR);
        }
    }
}
