//! Main-camera filtering after Bevy builds the frustum list and before render extraction.
use std::{any::TypeId, collections::HashSet};

use super::slice::{SliceDraw, SliceView, TerrainSlice};
use super::submission::{DrawSlice, TerrainOrder, ViewTerrain};
use bevy::render::view::NoIndirectDrawing;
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
use voxel_world::{ReadVoxels, StreamingAnchor, VoxelReader};

/// Selects whether the streaming camera removes back-facing opaque and cutout terrain groups.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FaceCulling {
    /// Keep every direction that survived section visibility.
    #[default]
    Disabled,
    /// Skip groups wholly facing away from the perspective eye.
    Enabled,
}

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
        app.add_plugins(super::TerrainOrder::default())
            .insert_resource(*self)
            .init_resource::<SectionGraph>()
            .init_resource::<FaceCulling>()
            .add_observer(SectionGraph::unload)
            .add_observer(SectionGraph::update_edits)
            .add_systems(
                PostUpdate,
                TerrainVisibility::filter
                    .after(VisibilitySystems::CheckVisibility),
            );
    }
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
    order: Res<'w, TerrainOrder>,
    mode: Res<'w, SectionCulling>,
    facing: Res<'w, FaceCulling>,
    voxels: Option<VoxelReader<'w, 's>>,
    slices: Query<
        'w,
        's,
        (
            &'static TerrainSlice,
            Option<&'static Aabb>,
            Option<&'static Mesh3d>,
        ),
    >,
}

/// Per-camera data needed to filter the frustum list and build the main pass draw plan.
type StreamingView<'a> = (
    Entity,
    &'a Camera,
    &'a Projection,
    &'a GlobalTransform,
    &'a mut VisibleEntities,
    Has<NoIndirectDrawing>,
);

impl TerrainVisibility<'_, '_> {
    /// Filters the sorted camera list in place; light views and unrelated meshes retain their own visibility.
    fn filter(
        terrain: TerrainVisibility<'_, '_>,
        mut submissions: ResMut<'_, ViewTerrain>,
        mut view: Local<'_, ViewReach>,
        cameras: Query<'_, '_, StreamingView<'_>, With<StreamingAnchor>>,
        mut census: Option<ResMut<'_, SectionCensus>>,
    ) {
        submissions.near = *terrain.order == TerrainOrder::Near;
        submissions.views.retain(|id, _| cameras.contains(*id));
        for draws in submissions.views.values_mut() {
            draws.meshes.clear();
        }
        // Extraction recycles two plan buffers. Publish an empty plan on every registry-less frame.
        let Some(voxels) = &terrain.voxels else {
            view.revision = None;
            return;
        };
        let mut sample = census.as_deref_mut().filter(|s| !s.sampled);
        if *terrain.mode == SectionCulling::Measure && sample.is_none() {
            return;
        }
        for (id, camera, projection, transform, mut visible, direct) in cameras
        {
            // The monotone traversal assumes rays diverge from a common eye.
            if !camera.is_active
                || !matches!(projection, Projection::Perspective(_))
            {
                continue;
            }
            let origin = transform.translation();
            let cell = origin.floor().as_ivec3();
            // Inside opaque terrain backfaces expose distant geometry. Unknown eye cells also fail open.
            let can_cull = voxels.block(cell).is_some_and(|id| {
                !voxels.registry().state(id).is_full_occluder()
            });
            let plan = direct
                && *terrain.mode == SectionCulling::Cull
                && matches!(
                    *terrain.order,
                    TerrainOrder::Asset | TerrainOrder::Near
                );
            let mut draws = plan.then(|| {
                let camera = submissions.views.entry(id).or_default();
                camera.eye = origin;
                &mut camera.meshes
            });
            if !can_cull && sample.is_none() && !plan {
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
            let mut slice_view = SliceView::builder()
                .graph(&terrain.graph)
                .reach(can_cull.then_some(&mut *view))
                .face_eye(
                    (*terrain.facing == FaceCulling::Enabled).then_some(origin),
                )
                .partial(plan)
                .build();
            visible.get_mut(TypeId::of::<Mesh3d>()).retain(|&entity| {
                let Ok((slice, bounds, mesh)) = terrain.slices.get(entity)
                else {
                    return true;
                };
                if let Some((sample, sections)) = &mut census {
                    sections[0].insert(slice.pos);
                    sample.triangles[0] += slice.triangles;
                }
                let indices = match slice.draw(bounds, &mut slice_view) {
                    SliceDraw::Hidden => {
                        return *terrain.mode == SectionCulling::Measure;
                    },
                    SliceDraw::Full => None,
                    SliceDraw::Partial(runs) => Some(runs),
                };
                if let Some((sample, sections)) = &mut census {
                    sections[1].insert(slice.pos);
                    sample.triangles[1] +=
                        indices.as_ref().map_or(slice.triangles, |runs| {
                            runs.iter().map(|r| r.len() / 3).sum()
                        });
                }
                if slice.directional.is_some()
                    && let Some(draws) = draws.as_deref_mut()
                    && let Some(mesh) = mesh
                {
                    let center = slice.pos.origin().as_vec3()
                        + Vec3::splat(Chunk::SIZE as f32 * 0.5);
                    draws.insert(
                        mesh.id().untyped(),
                        DrawSlice {
                            distance: origin.distance_squared(center).to_bits(),
                            indices,
                        },
                    );
                }
                true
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
    use crate::visibility::DirectionalFaces;
    use crate::visibility::SectionPortals;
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
    use voxel_render::FaceDirections;
    use voxel_world::{ChunkCoord, ChunkData, ChunkMap, NeedsMesh, VoxelWorld};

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
                TerrainSlice::builder().pos(target).triangles(12).build(),
                Aabb::from_min_max(Vec3::ZERO, Vec3::ONE),
            ))
            .id();
        let overhang = world
            .spawn((
                TerrainSlice::builder().pos(target).triangles(2).build(),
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

    /// A world environment added after a camera has rendered must preserve its original backend.
    #[test]
    fn backend_is_selected_only_at_camera_creation() {
        let mut app = App::new();
        app.add_plugins(TerrainOrder::Near);
        let camera = app.world_mut().spawn(Camera3d::default()).id();
        let early = app
            .world_mut()
            .spawn(voxel_render::CameraEnvironment::default())
            .id();
        app.update();
        app.world_mut()
            .entity_mut(camera)
            .insert(voxel_render::CameraEnvironment::default());
        app.world_mut()
            .entity_mut(early)
            .insert(Camera3d::default());
        app.update();
        assert!(app.world().get::<NoIndirectDrawing>(camera).is_none());
        assert!(app.world().get::<NoIndirectDrawing>(early).is_some());
    }

    /// Removing the registry invalidates both frame buffers even when camera and mesh entities survive.
    #[test]
    fn missing_registry_clears_each_recycled_plan() {
        let (mut app, _, _) = scene();
        let cam = app
            .world_mut()
            .spawn((Camera3d::default(), StreamingAnchor))
            .id();
        let id = Handle::<Mesh>::default().id().untyped();
        app.world_mut().remove_resource::<Blocks>();
        for _ in 0..2 {
            app.world_mut()
                .resource_mut::<ViewTerrain>()
                .views
                .entry(cam)
                .or_default()
                .meshes
                .insert(
                    id,
                    DrawSlice {
                        distance: 1,
                        indices: None,
                    },
                );
            app.update();
            assert!(
                app.world()
                    .resource::<ViewTerrain>()
                    .views
                    .get(&cam)
                    .is_none_or(|draws| draws.meshes.is_empty())
            );
        }
    }

    /// Camera switches and remeshing must immediately discard plans keyed to the previous camera or mesh.
    #[test]
    fn draw_plans_follow_the_active_camera_and_current_mesh() {
        let (mut app, _, _) = scene();
        app.insert_resource(SectionCulling::Cull)
            .insert_resource(TerrainOrder::Near);
        let world = app.world_mut();
        let cameras = [0., 3.].map(|x| {
            world
                .spawn((
                    Camera3d::default(),
                    voxel_render::CameraEnvironment::default(),
                    GlobalTransform::from_translation(Vec3::new(x, 2., 2.)),
                ))
                .id()
        });
        let [player, spectator] = cameras;
        for camera in cameras {
            assert!(world.get::<NoIndirectDrawing>(camera).is_some());
        }
        let assets = Assets::<Mesh>::default();
        let first = assets.reserve_handle();
        let replacement = assets.reserve_handle();
        let terrain = world
            .spawn((
                TerrainSlice::builder()
                    .pos(ChunkPos::default())
                    .triangles(6)
                    .directional(Some(DirectionalFaces::default()))
                    .build(),
                Aabb::from_min_max(Vec3::ZERO, Vec3::ONE),
                Mesh3d(first.clone()),
            ))
            .id();
        for camera in cameras {
            world
                .get_mut::<VisibleEntities>(camera)
                .unwrap()
                .get_mut(TypeId::of::<Mesh3d>())
                .push(terrain);
        }
        world.entity_mut(player).insert(StreamingAnchor);
        app.update();
        let maps = &app.world().resource::<ViewTerrain>().views;
        assert!(maps[&player].meshes.contains_key(&first.id().untyped()));
        assert!(!maps.contains_key(&spectator));
        let world = app.world_mut();
        world.entity_mut(player).remove::<StreamingAnchor>();
        world.entity_mut(spectator).insert(StreamingAnchor);
        world
            .entity_mut(terrain)
            .insert(Mesh3d(replacement.clone()));
        app.update();
        let maps = &app.world().resource::<ViewTerrain>().views;
        assert!(!maps.contains_key(&player));
        assert_eq!(maps[&spectator].meshes.len(), 1);
        assert!(
            maps[&spectator]
                .meshes
                .contains_key(&replacement.id().untyped())
        );
        app.world_mut().despawn(terrain);
        app.update();
        assert!(
            app.world().resource::<ViewTerrain>().views[&spectator]
                .meshes
                .is_empty()
        );
    }

    /// The plan and census must agree as the eye moves from outside a mesh to inside its bounds.
    #[test]
    fn camera_plan_and_census_share_visible_triangles() {
        use voxel_chunk::ChunkNeighborhood;
        use voxel_mesh::{ChunkMesher, MeshScratch};
        use voxel_render::TerrainFaces;

        let (mut app, rock, _) = scene();
        app.insert_resource(SectionCulling::Cull)
            .insert_resource(FaceCulling::Enabled)
            .insert_resource(TerrainOrder::Near);
        // 4x4x4 isolated cubes have 768 triangles, with 128 per axial direction.
        let chunk = Chunk::from_fn(|p| {
            if p.as_ivec3()
                .to_array()
                .into_iter()
                .all(|v| (4..12).contains(&v) && v % 2 == 0)
            {
                rock
            } else {
                BlockId::AIR
            }
        });
        let data = ChunkMesher {
            registry: &app.world().resource::<Blocks>().0,
            neighborhood: &ChunkNeighborhood::new(Arc::new(chunk)),
            scratch: &mut MeshScratch::default(),
        }
        .build();
        let terrain = TerrainFaces::new(data.solid, FaceDirections::default());
        let faces = DirectionalFaces::from(&terrain);
        let mut meshes = Assets::<Mesh>::default();
        let triangles = terrain.primary.indices().unwrap().len() / 3;
        let mesh = meshes.add(terrain.primary);
        let world = app.world_mut();
        let id = world
            .spawn((
                Mesh3d(mesh.clone()),
                Aabb::from_min_max(Vec3::splat(4.), Vec3::splat(11.)),
                TerrainSlice::builder()
                    .pos(ChunkPos::default())
                    .triangles(triangles)
                    .directional(Some(faces))
                    .build(),
            ))
            .id();
        let camera = world
            .spawn((
                Camera3d::default(),
                voxel_render::CameraEnvironment::default(),
                StreamingAnchor,
            ))
            .id();
        world
            .get_mut::<VisibleEntities>(camera)
            .unwrap()
            .get_mut(TypeId::of::<Mesh3d>())
            .push(id);
        for (eye, expected, partial) in [
            (Vec3::splat(2.), 384, true),
            (Vec3::splat(6.), 768, false),
            // Hiding +Y and -Z leaves two disjoint runs in the default packing order.
            (Vec3::new(6., 2., 12.), 512, true),
            (Vec3::splat(12.), 384, true),
        ] {
            let world = app.world_mut();
            world
                .entity_mut(camera)
                .insert(GlobalTransform::from_translation(eye));
            world.insert_resource(SectionCensus::default());
            app.update();
            let world = app.world();
            let draw = &world.resource::<ViewTerrain>().views[&camera].meshes
                [&mesh.id().untyped()];
            assert_eq!(
                draw.indices
                    .as_ref()
                    .map(|runs| runs.iter().map(|r| r.len()).sum::<usize>()),
                partial.then_some(expected * 3)
            );
            assert_eq!(
                world.resource::<SectionCensus>().triangles,
                [768, expected]
            );
        }
    }

    /// Both layers count towards section visibility; blended meshes stay outside the directional draw plan.
    #[test]
    fn blended_layers_stay_visible_without_entering_the_draw_plan() {
        let (mut app, _, _) = scene();
        app.insert_resource(SectionCulling::Cull)
            .insert_resource(TerrainOrder::Near)
            .init_resource::<SectionCensus>();
        let world = app.world_mut();
        let cam = world
            .spawn((
                Camera3d::default(),
                voxel_render::CameraEnvironment::default(),
                StreamingAnchor,
            ))
            .id();
        let assets = Assets::<Mesh>::default();
        let solid = assets.reserve_handle();
        let blended = assets.reserve_handle();
        for (mesh, faces) in [
            (&solid, Some(DirectionalFaces::default())),
            (&blended, None),
        ] {
            let id = world
                .spawn((
                    Mesh3d(mesh.clone()),
                    TerrainSlice::builder()
                        .pos(ChunkPos::default())
                        .triangles(2)
                        .directional(faces)
                        .build(),
                ))
                .id();
            world
                .get_mut::<VisibleEntities>(cam)
                .unwrap()
                .get_mut(TypeId::of::<Mesh3d>())
                .push(id);
        }
        app.update();
        let world = app.world();
        assert_eq!(world.resource::<SectionCensus>().triangles, [4, 4]);
        let plan = &world.resource::<ViewTerrain>().views[&cam].meshes;
        assert!(plan.contains_key(&solid.id().untyped()));
        assert!(!plan.contains_key(&blended.id().untyped()));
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

    /// Only the streaming camera may skip an entire back-facing set, including faces outside a chunk.
    #[test]
    fn direction_uses_the_actual_face_planes_and_preserves_the_boundary() {
        let (mut app, _, _) = scene();
        app.insert_resource(SectionCulling::Cull);
        app.insert_resource(FaceCulling::Enabled);
        let world = app.world_mut();
        let west = ChunkPos(IVec3::NEG_X);
        let chunk = world
            .spawn((
                ChunkCoord(west),
                ChunkData(Arc::new(Chunk::Uniform(BlockId::AIR))),
            ))
            .id();
        world.resource_mut::<ChunkMap>().0.insert(west, chunk);
        let plane = world
            .spawn((
                TerrainSlice::builder()
                    .pos(ChunkPos::default())
                    .triangles(2)
                    .directional(Some(DirectionalFaces {
                        directions: Some(voxel_block::Face::East.into()),
                        ..default()
                    }))
                    .build(),
                Aabb::from_min_max(
                    Vec3::new(-2., 0., 0.),
                    Vec3::new(-2., 4., 4.),
                ),
            ))
            .id();
        let camera = world.spawn((Camera3d::default(), StreamingAnchor)).id();
        let kind = TypeId::of::<Mesh3d>();
        for (x, keep) in [(-3., false), (-2., true), (0., true)] {
            let world = app.world_mut();
            world
                .entity_mut(camera)
                .insert(GlobalTransform::from_translation(Vec3::new(
                    x, 3., 3.,
                )));
            let list = world
                .get_mut::<VisibleEntities>(camera)
                .unwrap()
                .into_inner()
                .get_mut(kind);
            list.clear();
            list.push(plane);
            app.update();
            assert_eq!(
                app.world()
                    .get::<VisibleEntities>(camera)
                    .unwrap()
                    .get(kind)
                    .contains(&plane),
                keep
            );
        }
    }
}
