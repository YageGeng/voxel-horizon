//! Reconcile attachments and start exposed water when a chunk or its neighbor arrives.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_block::{BlockId, BlockRegistry, BlockState, Face, FluidLevel};
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

use crate::{ChunkCoord, ChunkData, ChunkMap, Edited, FluidTicks, VoxelWorld};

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
    added: Query<
        'w,
        's,
        (Entity, &'static ChunkCoord, &'static ChunkData),
        Added<ChunkData>,
    >,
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
    ticks: ResMut<'w, FluidTicks>,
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
        mut edges: Local<'_, Vec<IVec3>>,
    ) {
        // Both attachment and water checks depend on the same newly joined faces.
        access.p0().collect(&mut cells, &mut edges);
        if !cells.is_empty() {
            access.p1().reconnect(&cells);
            cells.clear();
        }
    }

    /// Collects generated candidates, restored borders, and the already-loaded side of a join.
    fn collect(&mut self, cells: &mut Vec<IVec3>, edges: &mut Vec<IVec3>) {
        let mut batch = LoadBatch {
            registry: &self.registry.0,
            connections: cells,
            edges,
        };
        for (entity, coord, data) in &self.added {
            // Even an empty slice can finish a slope search suspended several chunks ago.
            self.ticks.resume(coord.0, batch.edges);
            let Ok((_, generated, edited)) = self.loaded.get_mut(entity) else {
                continue;
            };
            if let Some(mut generated) = generated {
                generated.collect_new(coord.0.origin(), batch.connections);
            }
            // Restored interiors already carry their saved edits and outstanding ticks.
            if !edited {
                batch.interior(coord.0, &data.0);
            }
            for side in Face::ALL {
                let other = ChunkPos(coord.0.0 + side.normal());
                let Some(&neighbor) = self.map.0.get(&other) else {
                    continue;
                };
                let Ok((adjacent, previous, neighbor_edited)) =
                    self.loaded.get(neighbor)
                else {
                    continue;
                };
                let both_new = self.added.contains(neighbor);
                // Inspect a shared face once even when both jobs finish in this batch.
                if both_new && entity > neighbor {
                    continue;
                }
                let check_links = edited || neighbor_edited;
                batch.border(coord.0, &data.0, side, &adjacent.0, check_links);
                batch.border(
                    other,
                    &adjacent.0,
                    side.opposite(),
                    &data.0,
                    check_links,
                );
                if !check_links
                    && !both_new
                    && let Some(previous) = previous
                    && let Some(border) =
                        previous.borders.get(side.opposite().index())
                {
                    // Clean chunks already agree on attachments apart from these links.
                    batch.connections.extend_from_slice(border);
                }
            }
        }
        self.ticks.seed(batch.edges);
    }
}

/// Accumulate changes against one immutable snapshot before publication dirties any chunks.
struct LoadBatch<'a> {
    registry: &'a BlockRegistry,
    connections: &'a mut Vec<IVec3>,
    edges: &'a mut Vec<IVec3>,
}

impl<'a> LoadBatch<'a> {
    /// Return the open target itself so a seam can wake a lower stream without
    /// looking it up again. Palette probes omit the still-unknown source family.
    fn outlet(
        &self,
        target: BlockId,
        source: Option<BlockId>,
    ) -> Option<&'a BlockState> {
        let state = self.registry.state(target);
        let open = !state.solid
            && state.fluid.is_none_or(|level| {
                level.amount() < FluidLevel::FULL
                    && source.is_none_or(|id| {
                        self.registry.state(id).block == state.block
                    })
            });
        open.then_some(state)
    }

    /// Seed generated sources only at or above the first opening in y-major storage.
    fn interior(&mut self, pos: ChunkPos, chunk: &Chunk) {
        let registry = self.registry;
        let source = |id| registry.is_fluid_source(id);
        if chunk.uniform().is_some() || !chunk.any_matching(source) {
            return;
        }
        // Water cannot drain upward. Skip the submerged layers below the first opening.
        let Some(first) =
            chunk.first_matching(|id| self.outlet(id, None).is_some())
        else {
            return;
        };
        let lowest = first.as_ivec3().y;
        chunk.for_each_matching(source, |local, id| {
            let p = local.as_ivec3();
            if p.y < lowest {
                return;
            }
            if Face::ALL.into_iter().any(|side| {
                if side == Face::Up {
                    return false;
                }
                // Out-of-slice neighbors are checked separately when their chunks join.
                let [x, y, z] = (p + side.normal()).as_uvec3().to_array();
                LocalPos::new(x, y, z).is_some_and(|to| {
                    self.outlet(chunk.get(to), Some(id)).is_some()
                })
            }) {
                self.edges.push(pos.origin() + p);
            }
        });
    }

    /// Restrict fluid probes to the joined faces, independently of restored attachments.
    fn border(
        &mut self,
        pos: ChunkPos,
        data: &Chunk,
        side: Face,
        adjacent: &Chunk,
        check_links: bool,
    ) {
        let registry = self.registry;
        // Palette slots reject dry chunks cheaply. A solid opposite face also closes
        // the seam even when the rest of that chunk contains air or shallow water.
        let water = side != Face::Up
            && data
                .any_matching_on_face(side, |id| registry.is_fluid_source(id))
            && adjacent.any_matching_on_face(side.opposite(), |id| {
                self.outlet(id, None).is_some()
            });
        let dependent = |id| {
            registry.has_connections(id)
                || registry
                    .support(id)
                    .is_some_and(|(holder, _)| holder == side)
        };
        let links =
            check_links && !data.uniform().is_some_and(|id| !dependent(id));
        if !water && !links {
            return;
        }
        // Pair equal tangential coordinates, wrapping only the boundary axis.
        let origin = pos.origin();
        for (local, opposite) in
            LocalPos::face(side).zip(LocalPos::face(side.opposite()))
        {
            let id = data.get(local);
            let cell = origin + local.as_ivec3();
            if water
                && registry.is_fluid_source(id)
                && let Some(target) =
                    self.outlet(adjacent.get(opposite), Some(id))
            {
                self.edges.push(cell);
                // A lower stream adjusts on its own tick, not the source's.
                if target.fluid.is_some() {
                    self.edges.push(cell + side.normal());
                }
            }
            if links
                && (dependent(id)
                    || (side == Face::Down
                        && registry.state(id).fluid.is_some()
                        && data
                            .visuals()
                            .is_some_and(|v| v.at(local).is_some())))
            {
                self.connections.push(cell);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc};

    use super::*;

    /// Use the shipped fluid family and collision properties, including passable plants.
    fn blocks() -> Blocks {
        voxel_assets::ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap()
        .blocks
    }

    /// Flat water has no outlet. A submerged opening wakes its sides and ceiling only.
    #[test]
    fn only_sources_facing_a_real_outlet_need_ticks() {
        let registry = blocks().0;
        let state = |name| {
            registry.default_state(registry.block_by_name(name).unwrap())
        };
        let water = state("water");
        let mut edges = Vec::new();
        let mut links = Vec::new();
        let mut batch = LoadBatch {
            registry: &registry,
            edges: &mut edges,
            connections: &mut links,
        };
        let pos = ChunkPos(IVec3::new(-2, 4, 1));
        let sea = Chunk::from_fn(|local| {
            if local.as_ivec3().y < 12 {
                water
            } else {
                BlockId::AIR
            }
        });
        batch.interior(pos, &sea);
        batch.border(pos, &sea, Face::East, &sea, false);
        batch.border(pos, &sea, Face::Up, &Chunk::Uniform(BlockId::AIR), false);
        assert!(batch.edges.is_empty());

        let gap = LocalPos::new(8, 8, 8).unwrap();
        let at = pos.origin() + gap.as_ivec3();
        for (target, count) in [
            (water, 0),
            (state("stone"), 0),
            (registry.with_property(water, "level", "8").unwrap(), 0),
            (registry.with_property(water, "level", "3").unwrap(), 5),
            (state("veloren_flora"), 5),
            (BlockId::AIR, 5),
        ] {
            let mut section = Chunk::Uniform(water);
            section.set(gap, target);
            batch.interior(pos, &section);
            assert_eq!(batch.edges.len(), count, "{target:?}");
            if count != 0 {
                for side in Face::ALL {
                    assert_eq!(
                        batch.edges.contains(&(at - side.normal())),
                        side != Face::Up
                    );
                }
            }
            batch.edges.clear();
        }
    }

    /// Joining in either order must wake each source and any lower stream exactly once.
    #[test]
    fn joined_faces_seed_once_across_negative_and_vertical_seams() {
        let blocks = blocks();
        let registry = &blocks.0;
        let stone =
            registry.default_state(registry.block_by_name("stone").unwrap());
        let water =
            registry.default_state(registry.block_by_name("water").unwrap());
        let stream = registry.with_property(water, "level", "3").unwrap();
        for (lip, side, target) in [
            (IVec3::new(-1, 4, 7), Face::East, BlockId::AIR),
            (IVec3::new(9, 32, 7), Face::Down, BlockId::AIR),
            (IVec3::new(3, 11, -32), Face::North, BlockId::AIR),
            (IVec3::new(-32, 8, 19), Face::West, stream),
            (IVec3::new(9, -32, 11), Face::Down, stream),
            (IVec3::new(13, 6, -1), Face::South, stream),
        ] {
            let across = lip + side.normal();
            for (reverse, together) in
                [(false, false), (true, false), (false, true)]
            {
                let mut app = App::new();
                app.init_resource::<ChunkMap>()
                    .init_resource::<FluidTicks>()
                    .insert_resource(blocks.clone())
                    .add_systems(Update, LoadedConnections::reconcile);
                let mut halves = [(lip, water), (across, target)];
                if reverse {
                    halves.reverse();
                }
                for (i, (cell, id)) in halves.into_iter().enumerate() {
                    let (pos, local) = ChunkPos::from_world(cell);
                    let mut chunk = Chunk::Uniform(stone);
                    chunk.set(local, id);
                    let world = app.world_mut();
                    let entity = world
                        .spawn((ChunkCoord(pos), ChunkData(Arc::new(chunk))))
                        .id();
                    world.resource_mut::<ChunkMap>().0.insert(pos, entity);
                    if i == 0 && !together {
                        app.update();
                        assert_eq!(
                            app.world()
                                .resource::<FluidTicks>()
                                .pending()
                                .count(),
                            0
                        );
                    }
                }
                app.update();
                let mut ticks = app.world_mut().resource_mut::<FluidTicks>();
                let due = ticks.take_due(FluidTicks::DELAY);
                if target == stream {
                    // A shallow stream across the seam also has to recompute its level.
                    assert_eq!(due.len(), 2);
                    assert!(due.contains(&lip) && due.contains(&across));
                } else {
                    assert_eq!(due, [lip]);
                }
                app.update();
                assert_eq!(
                    app.world().resource::<FluidTicks>().pending().count(),
                    0
                );
            }
        }
    }
}
