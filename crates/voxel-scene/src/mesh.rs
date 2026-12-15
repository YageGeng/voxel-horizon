//! Background meshing and swapping meshes into chunk entities.

use std::sync::Arc;

use crate::lighting::ChunkIllumination;
use bevy::asset::RenderAssetUsages;
use bevy::ecs::system::SystemParam;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use voxel_assets::Blocks;
use voxel_chunk::{ChunkNeighborhood, ChunkPos, SkyNeighborhood};
use voxel_mesh::{
    CellLights, ChunkMeshData, ChunkMesher, MeshBuffers, MeshScratch,
    WaterFlow, WaterImpact,
};
use voxel_render::{
    FaceDirections, IntoPlantMesh, MeshBuffersExt, SortableMesh, TerrainFaces,
    VoxelMaterials, WaterRegion,
};

use crate::eye::RenderAnchor;
use crate::translucent::{
    CheckTranslucentOrder, SortTask, SortWorkspace, TranslucentQuads,
};
use crate::visibility::{
    DirectionalFaces, FaceCulling, SectionGraph, SectionPortals, TerrainSlice,
};
use voxel_world::{
    ChunkCoord, ChunkData, ChunkMap, NeedsMesh, Retries, StreamingConfig,
    StreamingStats, TaskOutcome, WorldFloor,
};

/// Meshing in progress for mesh generation `seq`.
#[derive(Component, Debug)]
pub struct MeshTask {
    /// Generation this task belongs to.
    pub seq: u32,
    /// The running task.
    pub task: Task<TaskOutcome<BuiltMeshes>>,
}

/// Sparse landing sites from the same accepted revision as the visible water.
/// Flat lakes carry no component, so the spray budget never scans their cells.
#[derive(Component, Debug)]
pub struct WaterImpacts(pub Vec<WaterImpact>);

/// A bounded representation of exposed water, replaced on each accepted mesh swap.
#[derive(Component, Debug)]
pub struct WaterFlows {
    cells: Vec<WaterFlow>,
    moving_weight: f32,
    source_weight: f32,
}

impl From<Vec<WaterFlow>> for WaterFlows {
    /// Thin dense sheets on the worker. A few real currents among many still
    /// source candidates must survive even when the river biome is not yet known.
    fn from(mut cells: Vec<WaterFlow>) -> Self {
        const LIMIT: usize = 256;
        let mut moving_weight = 1.;
        let mut source_weight = 1.;
        if cells.len() > LIMIT {
            let moving = cells.iter().filter(|f| !f.level.is_source()).count();
            let thin_sources = moving < LIMIT;
            let (total, slots) = if thin_sources {
                let remaining = LIMIT - moving;
                let sources = cells.len() - moving;
                source_weight = sources as f32 / remaining as f32;
                (sources, remaining)
            } else {
                moving_weight = moving as f32 / LIMIT as f32;
                (moving, LIMIT)
            };
            // Exactly one group needs subsampling. Spread its slots evenly
            // over mesh order and preserve its total contribution to the mix.
            let mut phase = 0;
            cells.retain(|flow| {
                if flow.level.is_source() != thin_sources {
                    // Keep all moving cells if they fit; otherwise drop all sources.
                    return thin_sources;
                }
                phase += slots;
                if phase < total {
                    return false;
                }
                phase -= total;
                true
            });
            cells.shrink_to_fit();
        }
        Self {
            cells,
            moving_weight,
            source_weight,
        }
    }
}

impl WaterFlows {
    /// Yield each retained cell and how many samples of its kind it represents.
    pub fn samples(&self) -> impl Iterator<Item = (WaterFlow, f32)> + '_ {
        self.cells.iter().map(|&flow| {
            let weight = if flow.level.is_source() {
                self.source_weight
            } else {
                self.moving_weight
            };
            (flow, weight)
        })
    }
}

/// A chunk's finished meshes, assembled and compressed on a worker.
#[derive(Debug, typed_builder::TypedBuilder)]
pub struct BuiltMeshes {
    /// Boundary connectivity from the same worker snapshot, when requested.
    #[builder(default)]
    pub(crate) portals: Option<SectionPortals>,
    /// Optional incident-light samples built only for chunks containing visible item entities.
    #[builder(default)]
    pub lights: Option<CellLights>,
    /// Opaque mesh; `None` when the chunk shows none.
    #[builder(default)]
    pub solid: Option<Mesh>,
    /// Alpha-tested mesh (leaves, plants); `None` when the chunk shows none.
    #[builder(default)]
    pub cutout: Option<Mesh>,
    /// Shared volumetric vegetation, separate from directionally culled leaf faces.
    #[builder(default)]
    pub plants: Option<Mesh>,
    /// Directional metadata for the exposed solid mesh, carried intact to its terrain slice.
    #[builder(default, setter(skip))]
    solid_faces: DirectionalFaces,
    /// Cutout ranges belong to their own index buffer.
    #[builder(default, setter(skip))]
    cutout_faces: DirectionalFaces,
    /// Blended mesh; `None` when the chunk shows none.
    #[builder(default)]
    pub translucent: Option<Mesh>,
    /// Translucent indices and quad centres, kept for re-sorting; `None`
    /// when the chunk is too far away to be re-sorted.
    #[builder(default)]
    pub quads: Option<MeshBuffers>,
    /// Optical volumes generated from the same snapshot as the visible faces.
    #[builder(default)]
    pub water: Option<WaterRegion>,
    /// Active waterfalls, owned by their receiving chunk until the next swap.
    #[builder(default)]
    pub impacts: Option<WaterImpacts>,
    /// Keep flow sampling off the main thread and out of the authoritative world.
    #[builder(default)]
    pub flows: Option<WaterFlows>,
}

impl BuiltMeshes {
    /// Builds all render layers. Solid meshes live in the render world
    /// only. Translucent meshes of `resortable` chunks also keep a
    /// main-world copy and their quads, so their indices can be re-sorted
    /// in place as the camera moves; farther ones need neither.
    ///
    /// ponytail: Bevy re-uploads the whole mesh when its indices change;
    /// an index-only upload needs a custom render-world buffer.
    fn new(
        data: ChunkMeshData,
        resortable: bool,
        lights: Option<CellLights>,
        portals: Option<SectionPortals>,
        group_faces: Option<FaceDirections>,
    ) -> Self {
        let ChunkMeshData {
            solid,
            cutout,
            plants,
            translucent,
            water,
            impacts,
            flows,
        } = data;
        let (translucent, quads) = if translucent.is_empty() {
            (None, None)
        } else if resortable {
            let sorted = SortableMesh::from(translucent);
            (Some(sorted.mesh), Some(sorted.quads))
        } else {
            (
                Some(translucent.into_mesh(RenderAssetUsages::RENDER_WORLD)),
                None,
            )
        };
        let (solid, solid_faces) = Self::directional_layer(solid, group_faces);
        let (cutout, cutout_faces) =
            Self::directional_layer(cutout, group_faces);
        let mut built = Self::builder()
            .portals(portals)
            .lights(lights)
            .translucent(translucent)
            .solid(solid)
            .cutout(cutout)
            .plants(plants.into_plant_mesh())
            .quads(quads)
            .water((!water.is_empty()).then(|| WaterRegion::from(water)))
            .impacts((!impacts.is_empty()).then_some(WaterImpacts(impacts)))
            .flows((!flows.is_empty()).then(|| WaterFlows::from(flows)))
            .build();
        built.solid_faces = solid_faces;
        built.cutout_faces = cutout_faces;
        built
    }

    /// Both depth-writing layers share range construction, while shadows retain the full mesh.
    fn directional_layer(
        buffers: MeshBuffers,
        preferred: Option<FaceDirections>,
    ) -> (Option<Mesh>, DirectionalFaces) {
        if buffers.is_empty() {
            return (None, DirectionalFaces::default());
        }
        let faces = match preferred {
            Some(preferred) => TerrainFaces::new(buffers, preferred),
            None => TerrainFaces::from(
                buffers.into_mesh(RenderAssetUsages::RENDER_WORLD),
            ),
        };
        let directions = DirectionalFaces::from(&faces);
        (Some(faces.primary), directions)
    }
}

/// Keeps the material and its directional metadata together during replacement.
enum LayerMesh {
    Opaque(Mesh, DirectionalFaces),
    Cutout(Mesh, DirectionalFaces),
    Plants(Mesh),
    Translucent(Mesh),
}

/// Latest mesh generation requested for a chunk.
#[derive(Clone, Copy, Component, Debug, Default)]
pub struct MeshSeq(pub u32);

/// Child entities drawing a chunk; present once it was meshed.
#[derive(
    Clone, Copy, Component, Debug, Default, typed_builder::TypedBuilder,
)]
pub struct ChunkMeshes {
    /// Opaque draw.
    #[builder(default)]
    pub solid: Option<Entity>,
    /// Alpha-tested draw.
    #[builder(default)]
    pub cutout: Option<Entity>,
    /// Batched plant volumes.
    #[builder(default)]
    pub plants: Option<Entity>,
    /// Blended mesh.
    #[builder(default)]
    pub translucent: Option<Entity>,
}

/// A chunk that may be ready to mesh.
type MeshCandidate<'a> = (
    Entity,
    &'a ChunkCoord,
    &'a ChunkData,
    Option<&'a MeshSeq>,
    Has<ChunkIllumination>,
);
/// Chunks flagged for meshing with no task running.
type MeshCandidateFilter = (With<NeedsMesh>, Without<MeshTask>);
/// A chunk with a mesh task whose result may be ready.
type FinishedMesh<'a> = (
    Entity,
    &'a ChunkCoord,
    &'a mut MeshTask,
    &'a MeshSeq,
    Option<&'a ChunkMeshes>,
    Option<&'a Retries>,
    Has<NeedsMesh>,
);

/// World state needed to start meshing.
#[derive(SystemParam, typed_builder::TypedBuilder)]
pub(crate) struct MeshContext<'w, 's> {
    #[builder(default)]
    graph: Option<Res<'w, SectionGraph>>,
    #[builder(default)]
    facing: Option<Res<'w, FaceCulling>>,
    sky: Res<'w, crate::sky::SkyColumns>,
    map: Res<'w, ChunkMap>,
    blocks: Res<'w, Blocks>,
    config: Res<'w, StreamingConfig>,
    floor: Res<'w, WorldFloor>,
    loaded: Query<'w, 's, &'static ChunkData>,
    anchor: RenderAnchor<'w, 's>,
}

impl MeshContext<'_, '_> {
    /// Snapshot of `pos` and its neighbours, or `None` while an in-world
    /// neighbour has no data yet.
    fn neighborhood(
        &self,
        pos: ChunkPos,
        center: &ChunkData,
    ) -> Option<ChunkNeighborhood> {
        let mut hood = ChunkNeighborhood::new(Arc::clone(&center.0));
        // Share the immutable tile without delaying a mesh for late climate data.
        hood.biomes = self.map.0.biomes(pos.0.xz()).map(Arc::clone);
        for (offset, n) in pos.neighbors() {
            if n.0.y < ChunkPos::MIN_Y {
                hood.insert(offset, Arc::clone(&self.floor.0));
                continue;
            }
            if !n.in_world() {
                continue;
            }
            let data =
                self.map.0.get(&n).and_then(|e| self.loaded.get(*e).ok())?;
            hood.insert(offset, Arc::clone(&data.0));
        }
        Some(hood)
    }

    /// Starts meshing `hood` (the chunk at `pos`) on a worker; the
    /// translucent faces come back sorted for a camera at `eye`.
    fn task(
        &self,
        pos: ChunkPos,
        hood: ChunkNeighborhood,
        sky: SkyNeighborhood,
        eye: Vec3,
        needs_light: bool,
    ) -> Task<TaskOutcome<BuiltMeshes>> {
        let registry = Arc::clone(&self.blocks.0);
        let scan_portals = self
            .graph
            .as_ref()
            .is_some_and(|graph| graph.needs_scan(pos));
        let local_eye = eye - pos.origin().as_vec3();
        let group_faces = (self.facing.as_deref()
            == Some(&FaceCulling::Enabled))
        .then(|| {
            FaceDirections::behind(
                local_eye,
                Vec3::ZERO,
                Vec3::splat(voxel_chunk::Chunk::SIZE as f32),
            )
        });
        let resortable = SortTask::in_range(pos, eye);
        let span = tracing::debug_span!("mesh", chunk = ?pos.0);
        TaskOutcome::spawn(span, move || {
            let mut lights = needs_light.then(CellLights::default);
            let mut data = MeshScratch::with_thread_local(|scratch| {
                let mesher = ChunkMesher {
                    registry: &registry,
                    neighborhood: &hood,
                    scratch,
                };
                match &mut lights {
                    Some(cells) => {
                        mesher.build_with_cell_lights(pos, &sky, cells)
                    },
                    None => mesher.build_with_sky(pos, &sky),
                }
            });
            data.translucent.sort_back_to_front(local_eye);
            // Assemble and compress on the worker; the main thread only
            // adds the finished meshes.
            let portals = scan_portals.then(|| {
                SectionPortals::scan(hood.center(), |id| {
                    registry.state(id).is_full_occluder()
                })
            });
            BuiltMeshes::new(data, resortable, lights, portals, group_faces)
        })
    }
}

/// Everything finishing a mesh task touches: commands, mesh assets,
/// materials and statistics.
#[derive(SystemParam, typed_builder::TypedBuilder)]
pub(crate) struct MeshAssets<'w, 's> {
    commands: Commands<'w, 's>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: Res<'w, VoxelMaterials>,
    #[builder(default)]
    graph: Option<ResMut<'w, SectionGraph>>,
    stats: ResMut<'w, StreamingStats>,
    config: Res<'w, StreamingConfig>,
    anchor: RenderAnchor<'w, 's>,
}

impl MeshAssets<'_, '_> {
    /// Handles a finished task of chunk `entity`: installs the meshes,
    /// or retries a panicked task once. Returns whether meshes changed.
    fn finish(
        &mut self,
        entity: Entity,
        pos: ChunkPos,
        retried: u8,
        old: ChunkMeshes,
        outcome: TaskOutcome<BuiltMeshes>,
    ) -> bool {
        let data = match outcome.value {
            Ok(data) => data,
            Err(message) if retried < 1 => {
                tracing::warn!(
                    "chunk {:?} meshing panicked, retrying: {}",
                    pos.0,
                    message
                );
                self.commands.entity(entity).insert((NeedsMesh, Retries(1)));
                return false;
            },
            Err(message) => {
                tracing::warn!(
                    "chunk {:?} meshing failed twice, skipping: {}",
                    pos.0,
                    message
                );
                return false;
            },
        };
        self.stats.record_mesh(outcome.elapsed);
        if outcome.elapsed > StreamingStats::SLOW_TASK {
            tracing::warn!(
                "chunk {:?} meshing took {} ms",
                pos.0,
                outcome.elapsed.as_millis()
            );
        }
        // Empty and optical-only results still publish chunk state, but swap no render mesh.
        let swaps_mesh = old.solid.is_some()
            || old.cutout.is_some()
            || old.plants.is_some()
            || old.translucent.is_some()
            || data.solid.is_some()
            || data.cutout.is_some()
            || data.plants.is_some()
            || data.translucent.is_some();
        self.install(entity, pos, old, data);
        swaps_mesh
    }

    /// Swaps all layer meshes into the chunk's children and refreshes
    /// the translucent sort data.
    fn install(
        &mut self,
        entity: Entity,
        pos: ChunkPos,
        old: ChunkMeshes,
        built: BuiltMeshes,
    ) {
        if let (Some(graph), Some(portals)) = (&mut self.graph, built.portals) {
            graph.set(pos, portals);
        }
        let tracked = self.graph.as_ref().map(|_| pos);
        let solid = self.swap(
            entity,
            old.solid,
            built
                .solid
                .map(|mesh| LayerMesh::Opaque(mesh, built.solid_faces)),
            tracked,
        );
        let cutout = self.swap(
            entity,
            old.cutout,
            built
                .cutout
                .map(|mesh| LayerMesh::Cutout(mesh, built.cutout_faces)),
            tracked,
        );
        let plants = self.swap(
            entity,
            old.plants,
            built.plants.map(LayerMesh::Plants),
            tracked,
        );
        if old.plants.is_none()
            && let Some(child) = plants
        {
            self.commands.entity(child).insert(
                crate::vegetation::PlantPatch::from(pos)
                    .bundle(self.anchor.eye(), &self.config),
            );
        }
        let translucent = self.swap(
            entity,
            old.translucent,
            built.translucent.map(LayerMesh::Translucent),
            tracked,
        );
        // New layer children start casting; far ones drop out of the sun's shadow maps.
        let casts = ChunkMeshes::casts_shadow(self.anchor.chunk(), pos);
        for child in [solid, cutout, plants, translucent].into_iter().flatten()
        {
            if casts {
                self.commands.entity(child).remove::<NotShadowCaster>();
            } else {
                self.commands.entity(child).insert(NotShadowCaster);
            }
        }
        let mut chunk = self.commands.entity(entity);
        if let Some(cells) = built.lights {
            chunk.insert(ChunkIllumination(Some(cells)));
        }
        if let Some(water) = built.water {
            chunk.insert(water);
        } else {
            chunk.remove::<WaterRegion>();
        }
        // Removing the last column must retire its spray even if the pool remains.
        if let Some(impacts) = built.impacts {
            chunk.insert(impacts);
        } else {
            chunk.remove::<WaterImpacts>();
        }
        // A filled or drained channel can retain its chunk and lose its current.
        if let Some(flows) = built.flows {
            chunk.insert(flows);
        } else {
            chunk.remove::<WaterFlows>();
        }
        // Sorts started before this mesh carry its predecessor's quads;
        // dropping them cancels the tasks so they cannot overwrite it.
        let meshes = ChunkMeshes::builder()
            .solid(solid)
            .cutout(cutout)
            .plants(plants)
            .translucent(translucent)
            .build();
        let drawn = meshes.layers().next().is_some();
        chunk.insert(meshes).remove::<SortTask>();
        // Most chunks are all air or all stone. Only chunks with layers carry visibility,
        // so Bevy's per-frame visibility passes skip the tens of thousands of empty ones.
        if drawn {
            chunk.insert(ChunkMeshes::visibility(
                self.anchor.chunk(),
                pos,
                self.config.radius,
            ));
        } else {
            chunk.remove_with_requires::<Visibility>();
        }
        if translucent.is_some() {
            // The range and eye captured by the mesh worker may already be stale.
            chunk.insert(CheckTranslucentOrder);
        }
        // Quads exist exactly when a re-sortable translucent mesh does.
        if let Some(quads) = built.quads {
            chunk.insert((TranslucentQuads(quads), SortWorkspace::default()));
        } else {
            chunk.remove::<(TranslucentQuads, SortWorkspace)>();
        }
    }

    /// Points one layer's child at a new mesh, spawning or despawning
    /// the child as the layer gains or loses faces.
    fn swap(
        &mut self,
        chunk: Entity,
        child: Option<Entity>,
        draw: Option<LayerMesh>,
        tracked: Option<ChunkPos>,
    ) -> Option<Entity> {
        let Some(draw) = draw else {
            if let Some(child) = child {
                self.commands.entity(child).despawn();
            }
            return None;
        };
        let (mesh, directional, material) = match draw {
            LayerMesh::Opaque(mesh, faces) => {
                (mesh, Some(faces), &self.materials.solid)
            },
            LayerMesh::Cutout(mesh, faces) => {
                (mesh, Some(faces), &self.materials.cutout)
            },
            LayerMesh::Plants(mesh) => (mesh, None, &self.materials.plants),
            LayerMesh::Translucent(mesh) => {
                (mesh, None, &self.materials.translucent)
            },
        };
        let slice = tracked.map(|pos| {
            TerrainSlice::builder()
                .pos(pos)
                .directional(directional)
                .triangles(
                    mesh.indices().map_or(0, |indices| indices.len() / 3),
                )
                .build()
        });
        let mesh = Mesh3d(self.meshes.add(mesh));
        let mut entity = match child {
            Some(child) => {
                let mut entity = self.commands.entity(child);
                entity.insert(mesh);
                entity
            },
            None => self.commands.spawn((
                mesh,
                MeshMaterial3d(material.clone()),
                ChildOf(chunk),
            )),
        };
        if let Some(slice) = slice {
            entity.insert(slice);
        }
        Some(entity.id())
    }
}

impl ChunkMeshes {
    /// Horizontal distance, in chunks from the eye's chunk, within which terrain casts into
    /// the sun's shadow cascades. The cascades reach 160 blocks, and inside them the height
    /// map shadow already marches toward the sun from 70 blocks on (`terrain_shadow.wesl`),
    /// so no caster farther than 230 blocks from the eye can change a cascade texel. Chunks
    /// past this radius are at least (9 - √2) × 32 ≈ 243 blocks from an eye in its chunk.
    /// Without the cut Bevy stretches each cascade toward the sun and draws every loaded
    /// chunk in that direction into the last one.
    const SHADOW_CASTER_CHUNKS: f32 = 9.0;

    /// Whether the chunk at `pos` is near enough to the eye's chunk `anchor` to cast sun
    /// shadows. Without an eye every chunk casts.
    fn casts_shadow(anchor: Option<ChunkPos>, pos: ChunkPos) -> bool {
        anchor.is_none_or(|anchor| {
            RenderAnchor::within(anchor, pos, Self::SHADOW_CASTER_CHUNKS)
        })
    }

    /// The layer children this chunk draws.
    fn layers(&self) -> impl Iterator<Item = Entity> {
        [self.solid, self.cutout, self.plants, self.translucent]
            .into_iter()
            .flatten()
    }

    /// Follows the local camera radius even while distant terrain remains loaded.
    fn visibility(
        anchor: Option<ChunkPos>,
        pos: ChunkPos,
        radius: i32,
    ) -> Visibility {
        if anchor.is_some_and(|anchor| {
            RenderAnchor::within(anchor, pos, radius as f32)
        }) {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        }
    }

    /// Updates existing meshes when the view radius changes or the eye crosses a chunk boundary:
    /// their visibility and whether their layers cast sun shadows.
    pub(crate) fn update_visibility(
        mut commands: Commands<'_, '_>,
        anchor: RenderAnchor<'_, '_>,
        config: Res<'_, StreamingConfig>,
        mut last: Local<'_, Option<ChunkPos>>,
        mut chunks: Query<'_, '_, (&ChunkCoord, &mut Visibility, &Self)>,
        shadowless: Query<'_, '_, Has<NotShadowCaster>>,
    ) {
        let anchor = anchor.chunk();
        if anchor == *last && !config.is_changed() {
            return;
        }
        *last = anchor;
        for (coord, mut visibility, meshes) in &mut chunks {
            visibility.set_if_neq(Self::visibility(
                anchor,
                coord.0,
                config.radius,
            ));
            let casts = Self::casts_shadow(anchor, coord.0);
            // Only layers whose state flips are touched, so a crossing re-extracts a ring.
            for child in meshes.layers() {
                match shadowless.get(child) {
                    Ok(true) if casts => {
                        commands.entity(child).remove::<NotShadowCaster>();
                    },
                    Ok(false) if !casts => {
                        commands.entity(child).insert(NotShadowCaster);
                    },
                    _ => {},
                }
            }
        }
    }
}

impl MeshTask {
    /// Starts meshing chunks within the view radius that are flagged
    /// [`NeedsMesh`] and whose neighbours are all loaded, nearest first, up
    /// to `max_in_flight` running tasks. Chunks already meshing keep their
    /// flag and are retried when done.
    pub(crate) fn dispatch(
        mut commands: Commands<'_, '_>,
        candidates: Query<'_, '_, MeshCandidate<'_>, MeshCandidateFilter>,
        running: Query<'_, '_, (), With<MeshTask>>,
        context: MeshContext<'_, '_>,
    ) {
        let free = context
            .config
            .max_in_flight
            .saturating_sub(running.iter().count());
        let meshable = context.sky.meshable();
        if free == 0 || meshable.is_empty() {
            return;
        }
        let Some(anchor) = context.anchor.chunk() else {
            return;
        };
        let radius = context.config.radius as f32;
        // Cheap filtering and ordering first; neighbourhood snapshots (26
        // lookups and Arc clones each) are built only for chunks that will
        // actually start, nearest first.
        let mut nearest: Vec<_> = candidates
            .iter()
            .filter(|(_, coord, ..)| {
                RenderAnchor::within(anchor, coord.0, radius)
                    && meshable.contains(&coord.0.0.xz())
            })
            .map(|(entity, coord, data, seq, lit)| {
                (coord.0.distance_sq(anchor), entity, coord.0, data, seq, lit)
            })
            .collect();
        nearest.sort_unstable_by_key(|c| c.0);
        let ready = nearest.into_iter().filter_map(
            |(_, entity, pos, data, seq, lit)| {
                Some((entity, pos, seq, context.neighborhood(pos, data)?, lit))
            },
        );
        let eye = context.anchor.eye().unwrap_or_default();
        for (entity, pos, seq, hood, lit) in ready.take(free) {
            let sky = context.sky.snapshot(pos.0.xz());
            let seq = seq.map_or(0, |s| s.0).wrapping_add(1);
            let task = context.task(pos, hood, sky, eye, lit);
            commands
                .entity(entity)
                .remove::<NeedsMesh>()
                .insert((MeshTask { seq, task }, MeshSeq(seq)));
        }
    }

    /// Hands finished meshes to [`MeshAssets::finish`], at most
    /// `mesh_swaps_per_frame` per frame; results of an outdated
    /// generation are dropped.
    pub(crate) fn apply(
        mut tasks: Query<'_, '_, FinishedMesh<'_>>,
        mut assets: MeshAssets<'_, '_>,
    ) {
        let mut swaps = 0;
        for (entity, coord, mut task, seq, meshes, retries, dirty) in &mut tasks
        {
            if swaps >= assets.config.mesh_swaps_per_frame {
                break;
            }
            let Some(outcome) = check_ready(&mut task.task) else {
                continue;
            };
            assets.commands.entity(entity).remove::<MeshTask>();
            if dirty || task.seq != seq.0 {
                assets.stats.stale_dropped += 1;
                continue;
            }
            let old = meshes.copied().unwrap_or_default();
            let retried = retries.map_or(0, |r| r.0);
            if assets.finish(entity, coord.0, retried, old, outcome) {
                swaps += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{ecs::system::RunSystemOnce, mesh::Indices};
    use std::time::{Duration, Instant};
    use voxel_world::StreamingAnchor;

    /// Chunks cast sun shadows only within the caster radius around the eye's chunk, and
    /// every chunk casts before an eye exists.
    #[test]
    fn only_chunks_near_the_eye_cast_shadows() {
        let eye = Some(ChunkPos(IVec3::new(4, 2, -3)));
        let at = |x, y, z| ChunkPos(IVec3::new(4 + x, 2 + y, -3 + z));
        assert!(ChunkMeshes::casts_shadow(eye, at(0, 0, 0)));
        assert!(ChunkMeshes::casts_shadow(eye, at(9, 0, 0)));
        // Height does not matter: the sun reaches down onto columns.
        assert!(ChunkMeshes::casts_shadow(eye, at(0, -5, -9)));
        assert!(!ChunkMeshes::casts_shadow(eye, at(10, 0, 0)));
        assert!(!ChunkMeshes::casts_shadow(eye, at(7, 0, 7)));
        assert!(ChunkMeshes::casts_shadow(None, at(16, 0, 16)));
    }

    /// Active water gets first choice of the bounded survey. Subsampling
    /// either group preserves its total weight without amplifying isolated runs.
    #[test]
    fn crowded_surfaces_preserve_the_weight_of_real_currents() {
        use voxel_block::FluidLevel;
        for moving in [0, 1, 175, 255, 256, 257, 1_024] {
            let cells: Vec<_> = (0..1_024)
                .map(|i| WaterFlow {
                    cell: IVec3::new(i % 32, 0, i / 32),
                    level: if i < moving {
                        FluidLevel::FALLING
                    } else {
                        FluidLevel::SOURCE
                    },
                    slope: 0.,
                })
                .collect();
            let flows = WaterFlows::from(cells);
            assert_eq!(flows.samples().count(), 256);
            let mut currents = 0.;
            let mut sources = 0.;
            for (flow, weight) in flows.samples() {
                if flow.level.is_source() {
                    sources += weight;
                } else {
                    currents += weight;
                }
            }
            assert!((currents - moving as f32).abs() < 0.01);
            let expected = if moving < 256 { 1_024 - moving } else { 0 };
            assert!((sources - expected as f32).abs() < 0.01);
        }
    }

    /// A leaf-only chunk must retain the same directional ranges as opaque geometry.
    #[test]
    fn cutout_only_mesh_keeps_directional_ranges() {
        use voxel_mesh::PackedVertex;
        let mut leaves = MeshBuffers::default();
        const QUADS_PER_SIDE: usize = 256;
        for i in 0..QUADS_PER_SIDE * 2 {
            let start = leaves.vertices().len() as u32;
            for mut position in
                [Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y]
            {
                if i % 2 == 1 {
                    position.x = -position.x;
                }
                leaves.push(PackedVertex::builder().position(position).build());
            }
            leaves.indices.extend([0, 1, 2, 0, 2, 3].map(|v| start + v));
        }
        let data = ChunkMeshData::builder().cutout(leaves).build();
        let result = BuiltMeshes::new(
            data,
            false,
            None,
            None,
            Some(FaceDirections::default()),
        );
        let ranges = result.cutout_faces.ranges.unwrap();
        let hidden = FaceDirections::behind(Vec3::Z, Vec3::ZERO, Vec3::ZERO);
        assert_eq!(
            ranges
                .visible(hidden)
                .iter()
                .map(|r| r.len())
                .sum::<usize>(),
            6 * QUADS_PER_SIDE
        );
    }

    /// Builds two drawable faces in the order seen from x=10, with the requested index width boundary.
    fn translucent_data(vertices: usize) -> ChunkMeshData {
        ChunkMeshData::builder()
            .translucent({
                let mut buffers = MeshBuffers::builder()
                    .indices(vec![0, 1, 3, 1, 2, 3, 4, 5, 6, 4, 6, 7])
                    .quad_centers(vec![Vec3::X, Vec3::X * 3.])
                    .build();
                for _ in 0..vertices {
                    buffers.push(voxel_mesh::PackedVertex::default());
                }
                buffers
            })
            .build()
    }

    /// Retained geometry owns the input allocation while the drawable mesh uses Bevy's index width.
    #[test]
    fn retained_indices_reuse_the_worker_allocation() {
        for vertices in [8, 65_535, 65_536, 65_537] {
            let mut data = translucent_data(vertices);
            // The largest case references a vertex that cannot be represented by u16.
            *data.translucent.indices.last_mut().unwrap() = vertices as u32 - 1;
            let allocation = data.translucent.indices.as_ptr();
            let built = BuiltMeshes::new(data, true, None, None, None);
            let retained = built.quads.unwrap();
            assert_eq!(retained.indices.as_ptr(), allocation);
            let mesh = built.translucent.unwrap();
            let indices = mesh.indices().unwrap();
            assert_eq!(matches!(indices, Indices::U16(_)), vertices <= 65_535);
            assert!(
                indices
                    .iter()
                    .eq(retained.indices.iter().map(|&v| v as usize))
            );
        }
    }

    /// Near meshes arriving after the last camera move must publish current indices or request sortable geometry.
    #[test]
    fn late_mesh_uses_the_stationary_eye() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<StreamingConfig>()
            .init_resource::<StreamingStats>()
            .init_resource::<ChunkMap>()
            .insert_resource(VoxelMaterials::default());
        let world = app.world_mut();
        let pos = ChunkPos::default();
        let chunk = world.spawn((ChunkCoord(pos), MeshSeq(1))).id();
        world.resource_mut::<ChunkMap>().0.insert(pos, chunk);
        let anchor = world
            .spawn((
                StreamingAnchor,
                GlobalTransform::from_translation(Vec3::X * 10.),
            ))
            .id();
        let mut dispatch = Schedule::default();
        dispatch.add_systems(SortTask::start);
        dispatch.run(world);
        world.entity_mut(anchor).insert(GlobalTransform::default());
        dispatch.run(world);

        for resortable in [true, false] {
            let old =
                world.get::<ChunkMeshes>(chunk).copied().unwrap_or_default();
            let built = BuiltMeshes::new(
                translucent_data(8),
                resortable,
                None,
                None,
                None,
            );
            world
                .run_system_once_with(
                    move |In(built): In<BuiltMeshes>,
                          mut assets: MeshAssets<'_, '_>| {
                        assets.install(chunk, pos, old, built)
                    },
                    built,
                )
                .unwrap();
            dispatch.run(world);
            if resortable {
                assert!(
                    world.get::<SortTask>(chunk).is_some(),
                    "late geometry needs a resort"
                );
                let mut collect = Schedule::default();
                collect.add_systems(SortTask::apply);
                let deadline = Instant::now() + Duration::from_secs(10);
                while world.get::<SortTask>(chunk).is_some() {
                    assert!(Instant::now() < deadline, "sort did not complete");
                    collect.run(world);
                    std::thread::yield_now();
                }
                let child = world
                    .get::<ChunkMeshes>(chunk)
                    .unwrap()
                    .translucent
                    .unwrap();
                let handle = &world.get::<Mesh3d>(child).unwrap().0;
                assert_eq!(
                    world
                        .resource::<Assets<Mesh>>()
                        .get(handle)
                        .unwrap()
                        .indices()
                        .unwrap()
                        .iter()
                        .next(),
                    Some(4)
                );
            } else {
                assert!(
                    world.get::<NeedsMesh>(chunk).is_some(),
                    "late distant geometry needs a sortable copy"
                );
            }
        }
    }
}
