//! Main-camera filtering after Bevy builds the frustum list and before render extraction.
use std::{any::TypeId, collections::HashSet};

use bevy::{
    camera::{
        primitives::Aabb,
        visibility::{VisibilitySystems, VisibleEntities},
    },
    ecs::system::SystemParam,
    prelude::*,
};
use voxel_chunk::{Chunk, ChunkPos};

use super::{SectionGraph, ViewReach};
use crate::{ReadVoxels, StreamingAnchor, VoxelReader};

/// Enables the same worker connectivity data for a census or a live rendering comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Resource)]
pub enum SectionCulling {
    /// Keep the original draw list and collect a census when requested.
    Measure,
    /// Remove unreachable terrain from the active streaming camera's draw list.
    Cull,
}

impl Plugin for SectionCulling {
    /// Sets up the graph and its lifecycle only in apps that use section visibility.
    fn build(&self, app: &mut App) {
        app.insert_resource(*self)
            .init_resource::<SectionGraph>()
            .add_observer(SectionGraph::unload)
            .add_systems(
                PostUpdate,
                TerrainVisibility::filter
                    .after(VisibilitySystems::CheckVisibility)
                    .run_if(resource_exists::<voxel_assets::Blocks>),
            );
    }
}

/// One layer of a chunk, tracked independently so mixed-layer meshes are counted accurately.
#[derive(Component)]
pub(crate) struct TerrainSlice {
    pub(crate) pos: ChunkPos,
    pub(crate) triangles: usize,
}

/// Counts drawable terrain before and after section culling. Insert a fresh resource to sample once.
#[derive(Default, Resource, Debug)]
pub struct SectionCensus {
    /// Distinct chunks with visible terrain, before and after the connectivity test.
    pub sections: [usize; 2],
    /// Indexed triangles in visible terrain layers, before and after the connectivity test.
    pub triangles: [usize; 2],
    /// A valid camera list may contain no terrain.
    pub sampled: bool,
}

/// Terrain state shared by the eye lookup and the per-layer visibility test.
#[derive(SystemParam)]
struct TerrainVisibility<'w, 's> {
    graph: Res<'w, SectionGraph>,
    voxels: VoxelReader<'w, 's>,
    slices: Query<'w, 's, (&'static TerrainSlice, Option<&'static Aabb>)>,
}

impl TerrainVisibility<'_, '_> {
    /// Filters the sorted camera list in place; light views and unrelated meshes retain their own visibility.
    fn filter(
        mode: Res<'_, SectionCulling>,
        terrain: TerrainVisibility<'_, '_>,
        mut view: Local<'_, ViewReach>,
        cameras: Query<
            '_,
            '_,
            (&Camera, &Projection, &GlobalTransform, &mut VisibleEntities),
            With<StreamingAnchor>,
        >,
        mut census: Option<ResMut<'_, SectionCensus>>,
    ) {
        let mut sample = census.as_deref_mut().filter(|s| !s.sampled);
        if *mode == SectionCulling::Measure && sample.is_none() {
            return;
        }
        for (camera, projection, transform, mut visible) in cameras {
            // The monotone traversal assumes rays diverge from a common eye.
            if !camera.is_active
                || !matches!(projection, Projection::Perspective(_))
            {
                continue;
            }
            let cell = transform.translation().floor().as_ivec3();
            // Inside opaque terrain backfaces expose distant geometry. Unknown eye cells also fail open.
            let can_cull = terrain.voxels.block(cell).is_some_and(|id| {
                !terrain.voxels.registry().state(id).is_full_occluder()
            });
            if !can_cull && sample.is_none() {
                continue;
            }
            let eye = ChunkPos::from_world(cell).0;
            if can_cull
                && (eye != view.eye
                    || view.revision != Some(terrain.graph.revision))
            {
                view.reset(eye);
                view.revision = Some(terrain.graph.revision);
            }
            let mut census = sample
                .take()
                .map(|sample| (sample, [HashSet::new(), HashSet::new()]));
            visible.get_mut(TypeId::of::<Mesh3d>()).retain(|&entity| {
                let Ok((slice, bounds)) = terrain.slices.get(entity) else {
                    return true;
                };
                // Geometry extending outside its owning section may be visible through a neighbor.
                let keep = !can_cull
                    || view.visible(slice.pos, &terrain.graph)
                    || bounds.is_none_or(|aabb| {
                        let min = aabb.center - aabb.half_extents;
                        let max = aabb.center + aabb.half_extents;
                        min.min_element() < 0.
                            || max.max_element() > Chunk::SIZE as f32
                    });
                if let Some((sample, sections)) = &mut census {
                    sections[0].insert(slice.pos);
                    sample.triangles[0] += slice.triangles;
                    if keep {
                        sections[1].insert(slice.pos);
                        sample.triangles[1] += slice.triangles;
                    }
                }
                keep || *mode == SectionCulling::Measure
            });
            if let Some((sample, sections)) = census {
                sample.sections = sections.map(|set| set.len());
                sample.sampled = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ChunkCoord, ChunkData, ChunkMap, NeedsMesh, VoxelWorld,
        visibility::SectionPortals,
    };
    use bevy::ecs::system::RunSystemOnce;
    use std::{
        collections::{BTreeMap, HashMap},
        sync::Arc,
    };
    use voxel_assets::Blocks;
    use voxel_block::{
        BlockDataFile, BlockId, BlockStateFile, FromJson, ModelFile,
        RegistryBuilder, TextureRef, TextureTable,
    };
    use voxel_chunk::LocalPos;

    /// Supplies editable air and two fully occluding states for the camera and wall.
    fn scene() -> (App, BlockId, BlockId) {
        let mut app = App::new();
        let model = ModelFile::from_json(r##"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
            "up":{"texture":"t"},"down":{"texture":"t"},"east":{"texture":"t"},"west":{"texture":"t"},"south":{"texture":"t"},"north":{"texture":"t"}}}]}"##).unwrap();
        let state =
            BlockStateFile::from_json(r#"{"variants":{"":{"model":"cube"}}}"#)
                .unwrap();
        let data = BlockDataFile::from_json(
            r#"{"solid":true,"render_layer":"opaque"}"#,
        )
        .unwrap();
        let states = BTreeMap::from([
            ("rock".parse().unwrap(), state.clone()),
            ("ore".parse().unwrap(), state),
        ]);
        let blocks = BTreeMap::from([
            ("rock".parse().unwrap(), data.clone()),
            ("ore".parse().unwrap(), data),
        ]);
        let registry = RegistryBuilder::builder()
            .states(&states)
            .data(&blocks)
            .models(&HashMap::from([("cube".parse().unwrap(), model)]))
            .textures(&TextureTable(HashMap::from([(
                "t".parse().unwrap(),
                TextureRef { base_layer: 0 },
            )])))
            .tags(&BTreeMap::new())
            .build()
            .build()
            .unwrap();
        let rock =
            registry.default_state(registry.block_by_name("rock").unwrap());
        let ore =
            registry.default_state(registry.block_by_name("ore").unwrap());
        let mut chunk = Chunk::Uniform(BlockId::AIR);
        chunk.set(LocalPos::new(1, 0, 0).unwrap(), rock);
        let eye = app
            .world_mut()
            .spawn((
                ChunkCoord(ChunkPos::default()),
                ChunkData(Arc::new(chunk)),
            ))
            .id();
        app.init_resource::<ChunkMap>()
            .insert_resource(Blocks(Arc::new(registry)))
            .add_plugins(SectionCulling::Measure);
        app.world_mut()
            .resource_mut::<ChunkMap>()
            .0
            .insert(ChunkPos::default(), eye);
        (app, rock, ore)
    }

    /// Camera-only removal preserves shadow casters, unrelated meshes, and overhanging geometry.
    /// Dirty and unloaded blockers must release cached visibility before any replacement arrives.
    #[test]
    fn camera_list_tracks_blocker_lifecycle_and_preserves_other_views() {
        let (mut app, rock, _) = scene();
        let world = app.world_mut();
        let target = ChunkPos(IVec3::X * 2);
        let wall = ChunkPos(IVec3::X);
        let blocker = world
            .spawn((
                ChunkCoord(wall),
                ChunkData(Arc::new(Chunk::Uniform(rock))),
            ))
            .id();
        world.resource_mut::<ChunkMap>().0.insert(wall, blocker);
        let terrain = world
            .spawn((
                TerrainSlice {
                    pos: target,
                    triangles: 12,
                },
                Aabb::from_min_max(Vec3::ZERO, Vec3::ONE),
            ))
            .id();
        let overhang = world
            .spawn((
                TerrainSlice {
                    pos: target,
                    triangles: 2,
                },
                Aabb::from_min_max(Vec3::NEG_X, Vec3::ONE),
            ))
            .id();
        let item = world.spawn_empty().id();
        let camera = world.spawn((Camera3d::default(), StreamingAnchor)).id();
        let secondary = world.spawn(Camera::default()).id();
        let kind = TypeId::of::<Mesh3d>();
        let mut candidates = vec![terrain, overhang, item];
        candidates.sort_unstable();
        let shadow = world
            .spawn(bevy::camera::visibility::VisibleMeshEntities {
                entities: candidates.clone(),
            })
            .id();
        for eye in [camera, secondary] {
            world
                .get_mut::<VisibleEntities>(eye)
                .unwrap()
                .get_mut(kind)
                .clone_from(&candidates);
        }
        world
            .resource_mut::<SectionGraph>()
            .set(wall, SectionPortals::SEALED);
        world.init_resource::<SectionCensus>();
        app.update();
        assert_eq!(
            app.world()
                .get::<VisibleEntities>(camera)
                .unwrap()
                .get(kind),
            candidates
        );
        let sample = app.world().resource::<SectionCensus>();
        assert_eq!(sample.sections, [1, 1]);
        assert_eq!(sample.triangles, [14, 2]);
        app.insert_resource(SectionCulling::Cull);
        app.update();
        assert!(
            !app.world()
                .get::<VisibleEntities>(camera)
                .unwrap()
                .get(kind)
                .contains(&terrain)
        );
        assert_eq!(
            app.world()
                .get::<VisibleEntities>(secondary)
                .unwrap()
                .get(kind),
            candidates
        );
        assert_eq!(
            app.world()
                .get::<bevy::camera::visibility::VisibleMeshEntities>(shadow)
                .unwrap()
                .entities,
            candidates
        );
        for (eye, expected) in [(Vec3::X, true), (Vec3::ZERO, false)] {
            let world = app.world_mut();
            world
                .entity_mut(camera)
                .insert(GlobalTransform::from_translation(eye));
            world
                .get_mut::<VisibleEntities>(camera)
                .unwrap()
                .get_mut(kind)
                .clone_from(&candidates);
            world.insert_resource(SectionCensus::default());
            app.update();
            assert_eq!(
                app.world()
                    .get::<VisibleEntities>(camera)
                    .unwrap()
                    .get(kind)
                    .contains(&terrain),
                expected,
                "eye at {eye}"
            );
            assert_eq!(
                app.world().resource::<SectionCensus>().triangles,
                [14, if expected { 14 } else { 2 }]
            );
        }
        app.world_mut().despawn(blocker);
        app.world_mut()
            .get_mut::<VisibleEntities>(camera)
            .unwrap()
            .get_mut(kind)
            .clone_from(&candidates);
        app.update();
        assert_eq!(
            app.world()
                .get::<VisibleEntities>(camera)
                .unwrap()
                .get(kind),
            candidates
        );
    }

    /// Relighting and opaque-to-opaque edits preserve the cached wall; an opening invalidates it immediately.
    #[test]
    fn only_occlusion_edits_invalidate_connectivity() {
        let (mut app, rock, ore) = scene();
        let world = app.world_mut();
        let pos = ChunkPos(IVec3::X);
        let id = world
            .spawn((ChunkCoord(pos), ChunkData(Arc::new(Chunk::Uniform(rock)))))
            .id();
        world.resource_mut::<ChunkMap>().0.insert(pos, id);
        world
            .resource_mut::<SectionGraph>()
            .set(pos, SectionPortals::SEALED);
        let initial = world.resource::<SectionGraph>().revision;
        assert!(!world.resource::<SectionGraph>().needs_scan(pos));
        world.entity_mut(id).insert(NeedsMesh);
        assert_eq!(world.resource::<SectionGraph>().revision, initial);
        for (state, changed) in [(ore, false), (BlockId::AIR, true)] {
            world
                .run_system_once(move |mut edit: VoxelWorld<'_, '_>| {
                    edit.set_block(pos.origin(), state)
                })
                .unwrap()
                .unwrap();
            let graph = world.resource::<SectionGraph>();
            assert_eq!(graph.revision != initial, changed);
            assert_eq!(graph.needs_scan(pos), changed);
        }
        let mut graph = world.resource_mut::<SectionGraph>();
        graph.set(pos, SectionPortals::OPEN);
        let open_revision = graph.revision;
        assert!(!graph.needs_scan(pos));
        graph.invalidate(pos);
        assert!(graph.needs_scan(pos));
        assert_eq!(graph.revision, open_revision);
    }
}
