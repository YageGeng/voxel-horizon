//! Conservative section visibility for the main terrain camera.
mod camera;
mod portals;
mod slice;
mod submission;
pub use submission::TerrainOrder;

use std::collections::HashMap;

use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_block::Face;
use voxel_chunk::ChunkPos;

pub use camera::{FaceCulling, SectionCensus, SectionCulling};
pub(crate) use portals::SectionPortals;
pub(crate) use slice::{DirectionalFaces, TerrainSlice};
use voxel_world::{BlockShapesChanged, ChunkCoord};

/// Accepted connectivity for loaded sections. An absent result transmits sight until its worker finishes.
#[derive(Default, Resource)]
pub(crate) struct SectionGraph {
    sections: HashMap<ChunkPos, SectionPortals>,
    revision: u64,
}

impl SectionGraph {
    /// Remembers open sections too, so light-only and neighbor remeshes can skip the scan.
    pub(crate) fn needs_scan(&self, pos: ChunkPos) -> bool {
        !self.sections.contains_key(&pos)
    }

    /// Publishes accepted worker data; only an effective connectivity change invalidates traversal.
    pub(crate) fn set(&mut self, pos: ChunkPos, portals: SectionPortals) {
        let old = self
            .sections
            .insert(pos, portals)
            .unwrap_or(SectionPortals::OPEN);
        if old != portals {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Opens an edited or unloaded section conservatively until its next accepted scan.
    pub(crate) fn invalidate(&mut self, pos: ChunkPos) {
        if self
            .sections
            .remove(&pos)
            .is_some_and(|old| old != SectionPortals::OPEN)
        {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Drops stale connectivity only when an edit opens or closes a fully occluding cell.
    pub(crate) fn update_edits(
        event: On<'_, '_, BlockShapesChanged>,
        blocks: Res<'_, Blocks>,
        mut graph: ResMut<'_, Self>,
    ) {
        for &(cell, before, after) in &event.0 {
            let before = blocks.0.state(before);
            let after = blocks.0.state(after);
            if before.is_full_occluder() != after.is_full_occluder() {
                graph.invalidate(ChunkPos::from_world(cell).0);
            }
        }
    }

    /// Eviction makes this coordinate unknown until a new mesh snapshot is published.
    pub(crate) fn unload(
        event: On<'_, '_, Remove<ChunkCoord>>,
        chunks: Query<'_, '_, &ChunkCoord>,
        mut graph: ResMut<'_, Self>,
    ) {
        if let Ok(coord) = chunks.get(event.entity) {
            graph.invalidate(coord.0);
        }
    }
}

/// Memoized reachability relative to a single eye section, independent of viewing direction.
#[derive(Default)]
struct ViewReach {
    eye: ChunkPos,
    revision: Option<u64>,
    sections: HashMap<ChunkPos, u8>,
}

impl ViewReach {
    const REACHED: u8 = 1 << 6;

    /// Starts a new traversal; the eye can look out through any boundary of its own section.
    fn reset(&mut self, eye: ChunkPos) {
        self.eye = eye;
        self.sections.clear();
        self.sections
            .insert(eye, Self::REACHED | SectionPortals::ALL);
    }

    /// Tests whether any ray could enter the target, even if the target itself has no exits.
    fn visible(&mut self, target: ChunkPos, graph: &SectionGraph) -> bool {
        // Bound recursion for remote meshes retained after teleports or unusually large view distances.
        let steps = (target.0 - self.eye.0).abs().element_sum();
        steps > 64 || self.connections(target, graph) & Self::REACHED != 0
    }

    /// A straight ray only crosses boundaries away from the eye along each of the three axes.
    fn connections(&mut self, target: ChunkPos, graph: &SectionGraph) -> u8 {
        if let Some(&known) = self.sections.get(&target) {
            return known;
        }
        let portals = graph
            .sections
            .get(&target)
            .copied()
            .unwrap_or(SectionPortals::OPEN);
        let delta = target.0 - self.eye.0;
        let mut result = 0;
        for entry in Face::ALL {
            if delta.dot(entry.normal()) >= 0 {
                continue;
            }
            let nearer = ChunkPos(target.0 + entry.normal());
            if self.connections(nearer, graph) & (1 << entry.opposite().index())
                != 0
            {
                result |= Self::REACHED | portals.exits(entry);
                if result == Self::REACHED | SectionPortals::ALL {
                    break;
                }
            }
        }
        self.sections.insert(target, result);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wall remains drawable, blocks the next section, and opens immediately when invalidated.
    #[test]
    fn walls_stop_traversal_without_hiding_their_surface() {
        let mut graph = SectionGraph::default();
        let wall = ChunkPos(IVec3::X);
        let behind = ChunkPos(IVec3::X * 2);
        graph.set(wall, SectionPortals::SEALED);
        let mut view = ViewReach::default();
        view.reset(ChunkPos::default());
        assert!(view.visible(wall, &graph));
        assert!(!view.visible(behind, &graph));
        // A different ray may reach a diagonal target around the end of the wall.
        assert!(view.visible(ChunkPos(behind.0 + IVec3::Z), &graph));
        graph.set(wall, SectionPortals::OPEN);
        view.reset(ChunkPos::default());
        assert!(view.visible(behind, &graph));
        // The same wall cannot occlude a section from the reverse viewpoint.
        graph.set(wall, SectionPortals::SEALED);
        view.reset(ChunkPos(IVec3::X * 3));
        assert!(view.visible(behind, &graph));
    }

    /// Independent entries into a diagonal section must both contribute their reachable exits.
    #[test]
    fn diagonal_view_combines_separate_entry_faces() {
        use voxel_block::BlockId;
        use voxel_chunk::Chunk;

        let rock = BlockId(1);
        let junction = Chunk::from_fn(|p| {
            let p = p.as_ivec3();
            let west_to_up =
                p.z == 6 && ((p.y == 3 && p.x <= 9) || (p.x == 9 && p.y >= 3));
            let north_to_east = p.y == 12
                && ((p.x == 21 && p.z <= 16) || (p.z == 16 && p.x >= 21));
            if west_to_up || north_to_east {
                BlockId::AIR
            } else {
                rock
            }
        });
        let target = ChunkPos(IVec3::new(1, 0, 1));
        let mut graph = SectionGraph::default();
        graph.set(target, SectionPortals::scan(&junction, |id| id == rock));
        let mut view = ViewReach::default();
        view.reset(ChunkPos::default());
        let exits = view.connections(target, &graph);
        assert_ne!(exits & (1 << Face::Up.index()), 0);
        assert_ne!(exits & (1 << Face::East.index()), 0);
        assert_eq!(exits & (1 << Face::South.index()), 0);
    }
}
