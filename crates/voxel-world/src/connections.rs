//! Reconcile neighbor connections and provisional attachments when a chunk arrives.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_block::Face;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

use crate::{ChunkCoord, ChunkData, ChunkMap, Edited, VoxelWorld};

/// Generated candidates awaiting their first load, plus the borders needed by later loads.
#[derive(Component, Default)]
pub(crate) struct GeneratedConnections {
    pending: Vec<LocalPos>,
    borders: [Vec<IVec3>; 6],
}

impl From<Vec<LocalPos>> for GeneratedConnections {
    /// Carries exact candidate positions from the worker to the chunk entity.
    fn from(pending: Vec<LocalPos>) -> Self {
        Self {
            pending,
            ..Self::default()
        }
    }
}

impl GeneratedConnections {
    /// Queues all new candidates once and retains only positions on shared chunk faces.
    fn collect_new(&mut self, origin: IVec3, cells: &mut Vec<IVec3>) {
        let edge = Chunk::SIZE - 1;
        for local in std::mem::take(&mut self.pending) {
            let p = local.as_ivec3();
            let cell = origin + p;
            cells.push(cell);
            // A corner must be revisited when either horizontal neighbor arrives.
            for (side, on_border) in [
                (Face::West, p.x == 0),
                (Face::East, p.x == edge),
                (Face::North, p.z == 0),
                (Face::South, p.z == edge),
            ] {
                if on_border
                    && let Some(border) = self.borders.get_mut(side.index())
                {
                    border.push(cell);
                }
            }
        }
    }
}

/// Loaded chunk data used to collect a batch before applying connection changes.
#[derive(SystemParam, typed_builder::TypedBuilder)]
pub(crate) struct LoadedConnections<'w, 's> {
    added: Query<'w, 's, (Entity, &'static ChunkCoord), Added<ChunkData>>,
    loaded: Query<
        'w,
        's,
        (
            &'static ChunkData,
            Option<&'static mut GeneratedConnections>,
            Has<Edited>,
        ),
    >,
    map: Res<'w, ChunkMap>,
    registry: Res<'w, Blocks>,
}

impl LoadedConnections<'_, '_> {
    /// Recheck all newly joined faces before a chunk can be meshed.
    pub(crate) fn reconcile(
        mut access: ParamSet<
            '_,
            '_,
            (LoadedConnections<'_, '_>, VoxelWorld<'_, '_>),
        >,
        mut cells: Local<'_, Vec<IVec3>>,
    ) {
        access.p0().collect(&mut cells);
        if !cells.is_empty() {
            access.p1().reconnect(&cells);
            cells.clear();
        }
    }

    /// Collects generated candidates, restored borders, and the already-loaded side of a join.
    fn collect(&mut self, cells: &mut Vec<IVec3>) {
        for (entity, coord) in &self.added {
            let Ok((_, generated, edited)) = self.loaded.get_mut(entity) else {
                continue;
            };
            if let Some(mut generated) = generated {
                generated.collect_new(coord.0.origin(), cells);
            }
            for side in Face::ALL {
                let other = ChunkPos(coord.0.0 + side.normal());
                let Some(&neighbor) = self.map.0.get(&other) else {
                    continue;
                };
                let Ok((_, _, neighbor_edited)) = self.loaded.get(neighbor)
                else {
                    continue;
                };
                let both_new = self.added.contains(neighbor);
                if edited || neighbor_edited {
                    // Either side may own the attachment. Visit each pair only once
                    // when two independently loaded layers arrive in the same frame.
                    if both_new && entity > neighbor {
                        continue;
                    }
                    self.collect_border(entity, coord.0, side, cells);
                    self.collect_border(
                        neighbor,
                        other,
                        side.opposite(),
                        cells,
                    );
                } else if !both_new
                    && let Ok((_, Some(previous), _)) =
                        self.loaded.get(neighbor)
                    && let Some(border) =
                        previous.borders.get(side.opposite().index())
                {
                    // Untouched procedural terrain is internally consistent. Only
                    // generated links require another visit when the neighbor arrives.
                    cells.extend_from_slice(border);
                }
            }
        }
    }

    /// Only a connection or a support pointing across this seam needs reevaluation.
    fn collect_border(
        &self,
        entity: Entity,
        pos: ChunkPos,
        side: Face,
        cells: &mut Vec<IVec3>,
    ) {
        let Ok((data, _, _)) = self.loaded.get(entity) else {
            return;
        };
        let registry = &self.registry.0;
        let dependent = |id| {
            registry.has_connections(id)
                || registry
                    .support(id)
                    .is_some_and(|(holder, _)| holder == side)
        };
        if data.0.uniform().is_some_and(|id| !dependent(id)) {
            return;
        }
        let normal = side.normal();
        let edge = Chunk::SIZE as u32;
        let span = |v| match v {
            -1 => 0..1,
            1 => edge - 1..edge,
            _ => 0..edge,
        };
        for y in span(normal.y) {
            for z in span(normal.z) {
                for x in span(normal.x) {
                    let local = LocalPos::new(x, y, z)
                        .expect("bounded border coordinate");
                    let id = data.0.get(local);
                    if dependent(id)
                        || (side == Face::Down
                            && registry.state(id).fluid.is_some()
                            && data
                                .0
                                .visuals()
                                .is_some_and(|v| v.at(local).is_some()))
                    {
                        cells.push(pos.origin() + local.as_ivec3());
                    }
                }
            }
        }
    }
}
