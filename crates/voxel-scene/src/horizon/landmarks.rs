//! Draw an edited slice as a single unshadowed batch, independent of terrain jobs.
use super::{
    Horizon, HorizonCoverage, HorizonMaterial,
    mesh::{Geometry, LAMP, Painter, TEXTURED_WALL},
    proxies::MeshStamp,
    transition::Transition,
};
use crate::{ChunkMeshes, eye::RenderAnchor};
use bevy::{
    ecs::system::SystemParam,
    light::NotShadowCaster,
    mesh::MeshTag,
    prelude::*,
    shape::Aabb3d,
    tasks::{Task, futures::check_ready},
};
use std::{collections::HashMap, sync::Arc};
use typed_builder::TypedBuilder;
use voxel_assets::Blocks;
use voxel_block::Face;
use voxel_chunk::{Biome, Chunk, ChunkPos, LandmarkCell};
use voxel_core::GameState;
use voxel_render::ShaderOptions;
use voxel_world::{
    ChunkMap, Generator, LandmarkCursor, LandmarkWindow, Landmarks, TaskOutcome,
};

struct Batch {
    entity: Entity,
    job: Option<Task<TaskOutcome<PaintedSlice>>>,
}

/// Keep one panel number per quad, grouped by its local axis and exact support coordinate.
/// The worker records actual corners, so inset lamps need no special plane tolerance.
#[derive(TypedBuilder)]
pub(super) struct LandmarkPanels {
    pub(super) stamp: MeshStamp,
    pub(super) bounds: Aabb3d,
    pub(super) groups:
        bevy::platform::collections::HashMap<(usize, u32), Vec<u32>>,
    #[builder(default)]
    pub(super) retained: Option<Box<Mesh>>,
}

/// The worker owns both the independent quads and their certificate until registration.
pub(super) struct PaintedSlice {
    mesh: Mesh,
    panels: Option<LandmarkPanels>,
}

impl From<Mesh> for PaintedSlice {
    /// Index the two-triangle panels once on the worker, before the mesh leaves the painter.
    fn from(mesh: Mesh) -> Self {
        let panels = MeshStamp::read(&mesh).map(|stamp| {
            // Only render-only sources lose their buffers on upload. Editable assets
            // already retain the live geometry and must never fall back to a stale copy.
            let retained = (mesh.asset_usage
                == bevy::asset::RenderAssetUsages::RENDER_WORLD)
                .then(|| Box::new(mesh.clone()));
            let positions = mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .and_then(|v| v.as_float3())
                .expect("painted positions");
            let mut groups =
                bevy::platform::collections::HashMap::<_, Vec<u32>>::default();
            let mut min = Vec3A::INFINITY;
            let mut max = Vec3A::NEG_INFINITY;
            for (panel, &[a, _, c, _]) in
                positions.as_chunks::<4>().0.iter().enumerate()
            {
                // Opposite corners bound each axis-aligned panel and agree on exactly one axis.
                let (a, c) = (Vec3A::from_array(a), Vec3A::from_array(c));
                min = min.min(a.min(c));
                max = max.max(a.max(c));
                let axis = a.cmpeq(c).bitmask().trailing_zeros() as usize;
                groups
                    .entry((axis, a[axis].to_bits()))
                    .or_default()
                    .push(panel as u32);
            }
            LandmarkPanels::builder()
                .stamp(stamp)
                .bounds(Aabb3d::from_min_max(min, max))
                .groups(groups)
                .retained(retained)
                .build()
        });
        Self { mesh, panels }
    }
}

/// Only this exact painter result has one face per cell and direction.
#[derive(Component)]
pub(super) struct LandmarkSlice(
    pub(super) Option<(AssetId<Mesh>, LandmarkPanels)>,
);

impl LandmarkSlice {
    /// Bind the snapshot to its original handle. Callers also verify the live mesh stamp.
    pub(super) fn panels(&self, id: AssetId<Mesh>) -> Option<&LandmarkPanels> {
        let (source, panels) = self.0.as_ref()?;
        (*source == id).then_some(panels)
    }

    /// Bind the worker's mesh stamp to the asset ID, independently of the current draw.
    pub(super) fn store(
        painted: impl Into<PaintedSlice>,
        meshes: &mut Assets<Mesh>,
    ) -> (Self, Mesh3d) {
        let PaintedSlice { mesh, panels } = painted.into();
        let handle = meshes.add(mesh);
        (Self(panels.map(|p| (handle.id(), p))), Mesh3d(handle))
    }
}

#[derive(Default, Resource)]
pub(super) struct LandmarkView {
    batches: HashMap<ChunkPos, Batch>,
    // The cursor retains only revisions and unscheduled keys across frames.
    cursor: LandmarkCursor,
    material: Option<AssetId<HorizonMaterial>>,
}

#[derive(SystemParam, TypedBuilder)]
pub(super) struct Buildings<'w, 's> {
    horizon: Res<'w, Horizon>,
    anchor: RenderAnchor<'w, 's>,
    settings: Res<'w, ShaderOptions>,
    config: Res<'w, voxel_world::StreamingConfig>,
    coverage: Res<'w, HorizonCoverage>,
    landmarks: Res<'w, Landmarks>,
    map: Res<'w, ChunkMap>,
    near: Query<'w, 's, &'static Visibility, With<ChunkMeshes>>,
    blocks: Res<'w, Blocks>,
    generator: Res<'w, Generator>,
    meshes: ResMut<'w, Assets<Mesh>>,
}

impl Buildings<'_, '_> {
    /// Build a single revised slice on a worker without retaining the entire view.
    fn prepare(
        &self,
        pos: ChunkPos,
        cells: &Arc<[LandmarkCell]>,
    ) -> Task<TaskOutcome<PaintedSlice>> {
        let cells = Arc::clone(cells);
        // Hold immutable face neighbors only for this worker. A seam edit
        // requeues both sides without resending the unchanged chunk.
        let adjacent = Face::ALL.map(|face| {
            self.landmarks
                .chunks()
                .get(&ChunkPos(pos.0 + face.normal()))
                .map(|chunk| Arc::clone(&chunk.cells))
        });
        let blocks = Arc::clone(&self.blocks.0);
        let generator = Generator(Arc::clone(&self.generator.0));
        TaskOutcome::spawn(tracing::debug_span!("landmark_mesh"), move || {
            let mut mesh = Painter {
                blocks: &blocks,
                generator: &generator,
                // Landmarks fetch the selected mip on the GPU.
                albedos: &[],
            }
            .landmark(&cells, adjacent.each_ref().map(Option::as_deref));
            // Hand the render asset off to the GPU after upload while keeping an immutable
            // worker snapshot inside `LandmarkPanels` for any later coplanar clipping.
            mesh.asset_usage = bevy::asset::RenderAssetUsages::RENDER_WORLD;
            mesh.into()
        })
    }

    /// Hand over only once an actual near mesh is installed, including after teleports.
    fn visibility(
        &self,
        pos: ChunkPos,
        transition: Option<Transition>,
    ) -> (Visibility, MeshTag) {
        let ready = self
            .map
            .0
            .get(&pos)
            .and_then(|&e| self.near.get(e).ok())
            .is_some_and(|v| *v != Visibility::Hidden);
        // Tag only the overlap with an installed layer. If a teleported viewer
        // beats the new mesh, keep the full proxy visible until the cut can be shared.
        let crossing =
            ready && transition.is_some_and(|edge| edge.contains(pos));
        let visibility = if ready && !crossing {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        (
            visibility,
            MeshTag::with_type::<LandmarkView>(u32::from(crossing)),
        )
    }
}

impl LandmarkView {
    const MAX_RUNNING: usize = 2;

    /// Drop worker handles on exit. The entities themselves are scoped to the same game state.
    pub(super) fn clear(mut view: ResMut<'_, Self>) {
        *view = Self::default();
    }

    /// Replace only changed batches. Keep the installed mesh while its successor builds,
    /// but retire empty chunks immediately so demolition cannot leave a ghost.
    fn reconcile(
        &mut self,
        commands: &mut Commands<'_, '_>,
        scene: &Buildings<'_, '_>,
        eye: ChunkPos,
        material: &Handle<HorizonMaterial>,
    ) {
        let reach = scene.settings.atmosphere.horizon.blocks();
        let window = LandmarkWindow::horizon(eye.0.xz(), reach);
        if scene.landmarks.settled(&self.cursor, window) {
            return;
        }
        let batches = &mut self.batches;
        let mut active = batches.values().filter(|b| b.job.is_some()).count();
        scene
            .landmarks
            .diff(&mut self.cursor, window, |pos, cells| {
                let Some(cells) = cells else {
                    if let Some(batch) = batches.remove(&pos) {
                        active -= usize::from(batch.job.is_some());
                        commands.entity(batch.entity).try_despawn();
                    }
                    return true;
                };
                if active >= Self::MAX_RUNNING {
                    return false;
                }
                let batch = batches.entry(pos).or_insert_with(|| Batch {
                    entity: commands
                        .spawn((
                            Transform::from_translation(pos.origin().as_vec3()),
                            MeshMaterial3d(material.clone()),
                            NotShadowCaster,
                            MeshTag::with_type::<LandmarkView>(0),
                            Visibility::Hidden,
                            DespawnOnExit(GameState::InGame),
                        ))
                        .id(),
                    job: None,
                });
                active += usize::from(batch.job.is_none());
                batch.job = Some(scene.prepare(pos, cells));
                true
            });
    }

    /// Reconcile revisions even when the terrain has settled under a stationary camera.
    pub(super) fn sync(
        mut commands: Commands<'_, '_>,
        mut view: ResMut<'_, Self>,
        mut scene: Buildings<'_, '_>,
        mut visibility: Query<
            '_,
            '_,
            (&mut Visibility, &mut MeshTag),
            Without<ChunkMeshes>,
        >,
    ) {
        let eye = scene.anchor.chunk();
        let material = scene.horizon.material.as_ref();
        let next = material.map(Handle::id);
        if eye.is_none() || next != view.material {
            // A disabled horizon or new pack invalidates old material handles as well as jobs.
            for (_, batch) in view.batches.drain() {
                commands.entity(batch.entity).try_despawn();
            }
            view.cursor = LandmarkCursor::default();
            view.material = next;
        }
        let (Some(eye), Some(material)) = (eye, material) else {
            return;
        };
        view.reconcile(&mut commands, &scene, eye, material);
        let transition = Transition::new(eye, &scene.config, *scene.coverage);
        let Self {
            batches, cursor, ..
        } = &mut *view;
        for (&pos, batch) in batches {
            // Never install a superseded result while its replacement awaits a slot.
            if batch.job.is_some() && cursor.pending(pos) {
                batch.job = None;
            }
            if let Some(job) = &mut batch.job
                && let Some(done) = check_ready(job)
            {
                batch.job = None;
                match done.value {
                    Ok(mesh) => {
                        // Edits can also grow the bounds of an already visible building.
                        // Publish the unique-cell guarantee together with this exact source.
                        commands
                            .entity(batch.entity)
                            .remove::<bevy::camera::primitives::Aabb>()
                            .insert(LandmarkSlice::store(
                                mesh,
                                &mut scene.meshes,
                            ));
                    },
                    Err(error) => tracing::warn!(
                        "landmark mesh failed for {:?}: {}",
                        pos.0,
                        error
                    ),
                }
            }
            if let Ok((mut v, mut tag)) = visibility.get_mut(batch.entity) {
                let (next, mask) = scene.visibility(pos, transition);
                v.set_if_neq(next);
                tag.set_if_neq(mask);
            }
        }
    }
}

impl Painter<'_> {
    /// A one-cell halo covers all six seams. Each column fits the interior and
    /// both vertical neighbors into one word, including the negative border.
    fn landmark(
        &self,
        cells: &[LandmarkCell],
        adjacent: [Option<&[LandmarkCell]>; 6],
    ) -> Mesh {
        const SIDE: i32 = Chunk::SIZE + 2;
        const _: () = assert!(SIDE <= u64::BITS as i32);
        let mut occupied = [0u64; (SIDE * SIDE) as usize];
        let column =
            |p: IVec3| (p.x + 1 + SIDE * (p.z + 1)).cast_unsigned() as usize;
        let mut mark = |p: IVec3| {
            *occupied.get_mut(column(p)).expect("padded landmark column") |=
                1 << (p.y + 1);
        };
        for cell in cells {
            cell.solid_positions().for_each(&mut mark);
        }
        for (face, neighbor) in Face::ALL.into_iter().zip(adjacent) {
            let Some(neighbor) = neighbor else { continue };
            let normal = face.normal();
            let border = if normal.min_element() < 0 {
                1 - Chunk::SIZE
            } else {
                0
            };
            for cell in neighbor {
                for p in
                    cell.solid_positions().filter(|p| p.dot(normal) == border)
                {
                    mark(p + normal * Chunk::SIZE);
                }
            }
        }
        let mut geometry = Geometry::default();
        let mut colors = HashMap::new();
        for &cell in cells {
            // A solid light uses one emissive face instead of two coincident quads.
            let mut wall = cell;
            wall.solids.bits &= !cell.lights.bits;
            let walls = wall
                .solid_positions()
                .map(|p| (p, cell.solids.state, false));
            let lamps =
                cell.light_positions().map(|p| (p, cell.lights.state, true));
            for (p, state, glow) in walls.chain(lamps) {
                let color = *colors.entry((state, glow)).or_insert_with(|| {
                    if glow {
                        let power =
                            f32::from(self.blocks.emissions().level(state))
                                / 15.;
                        self.blocks.light_color(state).extend(LAMP + power)
                    } else {
                        // A two-block group shares one material, including on interior risers.
                        let (paint, layer) =
                            self.paint(state, Biome::Plains, false);
                        paint
                            .truncate()
                            .extend(TEXTURED_WALL + f32::from(layer))
                    }
                });
                for face in Face::ALL {
                    let neighbor = p + face.normal();
                    if occupied
                        .get(column(neighbor))
                        .is_some_and(|bits| bits & (1 << (neighbor.y + 1)) != 0)
                    {
                        continue;
                    }
                    geometry.landmark_face(p, face, color);
                }
            }
        }
        geometry.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;
    use std::collections::BTreeMap;
    use voxel_chunk::{LandmarkMask, LocalPos};

    /// Editing the certified handle while it has no draw must still revoke the shortcut.
    #[test]
    fn detached_landmark_edits_are_clipped_on_first_reattachment() {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let blocks = &rules.blocks.0;
        let generator =
            Generator::from_settings(&rules.worldgen, blocks, None).unwrap();
        let painter = Painter {
            blocks,
            generator: &generator,
            albedos: &[],
        };
        let (index, bits) = LocalPos::new(5, 7, 11).unwrap().landmark_address();
        let cell = LandmarkCell {
            index,
            solids: LandmarkMask {
                bits,
                state: blocks
                    .default_state(blocks.block_by_name("stone").unwrap()),
            },
            lights: default(),
        };
        let block = painter.landmark(&[cell], [None; 6]);
        assert_eq!(block.triangles().unwrap().count(), 12);
        #[derive(Debug)]
        enum Edit {
            Duplicate,
            RemoveAndReinsert,
            Reindex,
        }
        for (swap, edit) in [
            (false, Edit::Duplicate),
            (true, Edit::Duplicate),
            (false, Edit::RemoveAndReinsert),
            (false, Edit::Reindex),
        ] {
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, AssetPlugin::default()))
                .init_asset::<Mesh>()
                .add_plugins(super::super::HorizonMaterials);
            let (marker, draw) = LandmarkSlice::store(
                block.clone(),
                &mut app.world_mut().resource_mut::<Assets<Mesh>>(),
            );
            let entity = app
                .world_mut()
                .spawn((
                    marker,
                    draw.clone(),
                    MeshMaterial3d::<HorizonMaterial>::default(),
                    Visibility::Inherited,
                ))
                .id();
            app.update();
            if swap {
                let other = app
                    .world_mut()
                    .resource_mut::<Assets<Mesh>>()
                    .add(block.clone());
                app.world_mut().entity_mut(entity).insert(Mesh3d(other));
            } else {
                app.world_mut().entity_mut(entity).remove::<Mesh3d>();
            }
            app.update();
            let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
            let expected = if !matches!(edit, Edit::Reindex) {
                if matches!(edit, Edit::RemoveAndReinsert) {
                    // Even equal contents cannot recertify an ID after removal.
                    let removed = meshes.remove(draw.id()).unwrap();
                    meshes.insert(draw.id(), removed).unwrap();
                } else {
                    meshes.get_mut(&draw.0).unwrap().merge(&block).unwrap();
                }
                // Deliver the event while A is absent. The marker must be revoked by ID.
                app.update();
                assert!(
                    app.world()
                        .get::<LandmarkSlice>(entity)
                        .unwrap()
                        .0
                        .is_none()
                );
                12
            } else {
                // Simulate a missed notification: replace one face with a duplicate
                // without changing the handle, counts or any attribute buffer.
                let mesh = meshes.get_mut_untracked(&draw.0).unwrap();
                match mesh.indices_mut().unwrap() {
                    bevy::mesh::Indices::U16(v) => v.copy_within(..6, 6),
                    bevy::mesh::Indices::U32(v) => v.copy_within(..6, 6),
                }
                10
            };
            app.update();
            app.world_mut().entity_mut(entity).insert(draw);
            app.update();
            let world = app.world();
            let result = world.get::<Mesh3d>(entity).unwrap();
            let mesh =
                world.resource::<Assets<Mesh>>().get(result.id()).unwrap();
            assert_eq!(
                mesh.triangles().unwrap().count(),
                expected,
                "swap={swap} edit={edit:?}"
            );
        }
    }

    impl Painter<'_> {
        /// Use a valid solid and emissive mask so the readback exercises the real lamp inset.
        pub(in crate::horizon) fn lamp_facade(&self) -> (u16, Mesh) {
            let lamp = self
                .blocks
                .default_state(self.blocks.block_by_name("lamp").unwrap());
            assert!(self.blocks.state(lamp).solid);
            let mut cells = BTreeMap::new();
            for y in 0..32 {
                for x in 0..32 {
                    let (index, bit) =
                        LocalPos::new(x, y, 31).unwrap().landmark_address();
                    let cell = cells
                        .entry(index)
                        .or_insert_with(|| LandmarkCell { index, ..default() });
                    cell.solids = LandmarkMask {
                        state: lamp,
                        bits: cell.solids.bits | bit,
                    };
                    cell.lights = cell.solids;
                }
            }
            let cells = cells.into_values().collect::<Vec<_>>();
            assert!(
                LandmarkCell::valid_slice(&cells)
                    && LandmarkCell::valid_for(self.blocks, &cells)
            );
            (
                self.paint(lamp, Biome::Plains, false).1,
                self.landmark(&cells, [None; 6]),
            )
        }
    }

    /// Measure complete updates separately from the worker that emits each large valid slice.
    #[test]
    #[ignore = "CPU timing of large landmark installation and visibility changes"]
    fn measure_large_landmark_updates() {
        use std::time::Instant;
        use voxel_world::DistantResolution;
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let blocks = &rules.blocks.0;
        let state =
            blocks.default_state(blocks.block_by_name("stone").unwrap());
        let generator = Generator::from_settings(
            &rules.worldgen,
            blocks,
            Some(voxel_core::WorldSeed(20_261_128)),
        )
        .unwrap();
        let painter = Painter {
            blocks,
            generator: &generator,
            albedos: &[],
        };
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .add_plugins(super::super::HorizonMaterials);
        // Keep the original forest resident but transfer its vertex buffers before the edits.
        let tile = painter
            .build(IVec2::new(-6, 6), DistantResolution::Fine)
            .unwrap();
        let source = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(tile.mesh);
        let tree = app
            .world_mut()
            .spawn((
                Mesh3d(source.clone()),
                tile.canopies,
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
                Transform::from_xyz(-1536., 0., 1536.),
            ))
            .id();
        app.update();
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .get_mut(&source)
            .unwrap()
            .take_gpu_data()
            .unwrap();
        app.update();
        let mut slow = Vec::new();
        let entity = app
            .world_mut()
            .spawn((
                MeshMaterial3d::<HorizonMaterial>::default(),
                Visibility::Inherited,
                Transform::IDENTITY,
            ))
            .id();
        for (checker, faces) in [(false, 34_816), (true, 98_304)] {
            let mut masks = BTreeMap::new();
            for i in 0..Chunk::VOLUME {
                let pos = LocalPos::from_index(i).unwrap();
                let IVec3 { x, y, z } = pos.as_ivec3();
                let row = if checker { x + y + z } else { y };
                if row % 2 == 0 {
                    let (index, bit) = pos.landmark_address();
                    *masks.entry(index).or_insert(0u8) |= bit;
                }
            }
            let cells = masks
                .into_iter()
                .map(|(index, bits)| LandmarkCell {
                    index,
                    solids: LandmarkMask { bits, state },
                    lights: default(),
                })
                .collect::<Vec<_>>();
            assert!(
                LandmarkCell::valid_slice(&cells)
                    && LandmarkCell::valid_for(blocks, &cells)
            );

            // Exercise disjoint bounds, overlapping bounds without shared planes, then real cuts.
            for x in [-2048, -1504, -1536] {
                app.world_mut()
                    .entity_mut(entity)
                    .insert(Transform::from_xyz(x as f32, 192., 1760.));
                let clipped = checker && x == -1536;
                // Discard the first sample, including initial system setup and allocation.
                let mut timings = [[std::time::Duration::ZERO; 9]; 4];
                for rep in 0..=9 {
                    let start = Instant::now();
                    // Include index creation in the worker time, not in the measured update.
                    let mesh =
                        PaintedSlice::from(painter.landmark(&cells, [None; 6]));
                    let build = start.elapsed();
                    assert_eq!(mesh.mesh.indices().unwrap().len(), 6 * faces);
                    let world = app.world_mut();
                    // Exercise the same source registration used by completed landmark jobs.
                    let draw = LandmarkSlice::store(
                        mesh,
                        &mut world.resource_mut::<Assets<Mesh>>(),
                    );
                    world.entity_mut(entity).insert(draw);
                    let start = Instant::now();
                    app.update();
                    let install = start.elapsed();
                    let draw = |app: &App| {
                        app.world().get::<Mesh3d>(tree).unwrap().id()
                    };
                    assert_eq!(draw(&app) != source.id(), clipped);
                    app.world_mut()
                        .entity_mut(entity)
                        .insert(Visibility::Hidden);
                    let start = Instant::now();
                    app.update();
                    let hide = start.elapsed();
                    assert_eq!(draw(&app), source.id());
                    app.world_mut()
                        .entity_mut(entity)
                        .insert(Visibility::Inherited);
                    let start = Instant::now();
                    app.update();
                    let reveal = start.elapsed();
                    assert_eq!(draw(&app) != source.id(), clipped);
                    if rep > 0 {
                        for (series, value) in timings
                            .iter_mut()
                            .zip([build, install, hide, reveal])
                        {
                            series[rep - 1] = value;
                        }
                    }
                }
                let [build, install, hide, reveal] =
                    timings.map(|mut samples| {
                        samples.sort_unstable();
                        samples[4]
                    });
                eprintln!(
                    "landmark faces={faces} x={x} build={build:?} install={install:?} hide={hide:?} reveal={reveal:?}"
                );
                // Compare against the actual mesh build on this host, without a hardware-specific deadline.
                if install >= build || reveal >= build {
                    slow.push((faces, x));
                }
            }
        }
        assert!(
            slow.is_empty(),
            "main-thread work exceeded full slice construction: {slow:?}"
        );
    }

    /// A sealed lamp has no visible faces. Opening a single window should
    /// expose exactly one illuminated face without duplicating the lamp's wall.
    #[test]
    fn enclosed_lamps_are_occluded_until_a_window_opens() {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let blocks = &rules.blocks.0;
        let generator =
            Generator::from_settings(&rules.worldgen, blocks, None).unwrap();
        let painter = Painter {
            blocks,
            generator: &generator,
            // Landmarks fetch the selected mip on the GPU.
            albedos: &[],
        };
        let stone =
            blocks.default_state(blocks.block_by_name("stone").unwrap());
        let lamp = blocks.default_state(blocks.block_by_name("lamp").unwrap());
        for open in [false, true] {
            let mut cells = BTreeMap::new();
            for x in 0..3 {
                for y in 0..3 {
                    for z in 0..3 {
                        if open && (x, y, z) == (1, 1, 2) {
                            continue;
                        }
                        let (index, bit) =
                            LocalPos::new(x, y, z).unwrap().landmark_address();
                        let cube = cells.entry(index).or_insert_with(|| {
                            LandmarkCell { index, ..default() }
                        });
                        cube.solids.bits |= bit;
                        cube.solids.state = stone;
                        if (x, y, z) == (1, 1, 1) {
                            cube.lights = LandmarkMask {
                                bits: bit,
                                state: lamp,
                            };
                        }
                    }
                }
            }
            let mesh = painter
                .landmark(&cells.into_values().collect::<Vec<_>>(), [None; 6]);
            let Some(VertexAttributeValues::Float32x4(colors)) =
                mesh.attribute(Mesh::ATTRIBUTE_COLOR)
            else {
                unreachable!()
            };
            let light = colors
                .iter()
                .filter(|c| {
                    (LAMP..=super::super::mesh::LAMP_MAX).contains(&c[3])
                })
                .count();
            assert_eq!(light, if open { 4 } else { 0 });
            assert_eq!(
                mesh.count_vertices(),
                if open { 58 * 4 } else { 54 * 4 }
            );
        }
    }

    /// Removing a neighbor must expose exactly one previously hidden seam face in any direction.
    #[test]
    fn seam_neighbors_hide_only_the_touching_face() {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let blocks = &rules.blocks.0;
        let generator =
            Generator::from_settings(&rules.worldgen, blocks, None).unwrap();
        let painter = Painter {
            blocks,
            generator: &generator,
            // Landmarks fetch the selected mip on the GPU.
            albedos: &[],
        };
        let stone =
            blocks.default_state(blocks.block_by_name("stone").unwrap());
        let cell = |p: IVec3| {
            let (index, bits) = ChunkPos::from_world(p).1.landmark_address();
            LandmarkCell {
                index,
                solids: LandmarkMask { bits, state: stone },
                lights: default(),
            }
        };
        for side in Face::ALL {
            let delta = side.normal();
            let p = IVec3::splat(12) * (IVec3::ONE - delta.abs())
                + delta.max(IVec3::ZERO) * (Chunk::SIZE - 1);
            let center = [cell(p)];
            let border = [cell(p + delta)];
            let neighbors = Face::ALL
                .map(|other| (other == side).then_some(border.as_slice()));
            assert_eq!(
                painter.landmark(&center, neighbors).count_vertices(),
                5 * 4,
                "{side:?}"
            );
            assert_eq!(
                painter.landmark(&center, [None; 6]).count_vertices(),
                6 * 4
            );
        }
    }
}
