//! Select a safe spawn from generated geometry before publishing player positions.
use crate::Generator;
use bevy::prelude::*;
use std::collections::HashMap;
use voxel_block::{BlockId, BlockRegistry, ViewMedium};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_physics::PlayerMotion;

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

    /// Search nearby rings deterministically. Bound extra view checks even in dense forests.
    fn select(&mut self) -> IVec3 {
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
