//! Extend the view beyond the authoritative voxel ring without asking the server
//! for any new chunks. The fog follows the nearest unfinished tile, in every direction.
mod mesh;

use crate::{eye::RenderAnchor, fog};
use bevy::{
    ecs::system::SystemParam,
    light::NotShadowCaster,
    prelude::*,
    render::{render_resource::AsBindGroup, storage::ShaderBuffer},
    shader::ShaderRef,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use std::{collections::HashMap, sync::Arc, time::Duration};
use typed_builder::TypedBuilder;
use voxel_assets::Blocks;
use voxel_core::GameState;
use voxel_render::{
    FogBuffer, HeightMap, HeightPatch, ShaderOptions, SkyLight,
};
use voxel_world::{DistantTile, Generator, StreamingConfig, TaskOutcome};

pub(super) struct HorizonPlugin;

impl Plugin for HorizonPlugin {
    /// Only rendering clients have the shared sky and fog buffers.
    fn build(&self, app: &mut App) {
        if app.get_sub_app(bevy::render::RenderApp).is_none() {
            return;
        }
        app.add_plugins(MaterialPlugin::<HorizonMaterial>::default())
            .init_resource::<HorizonCoverage>()
            .init_resource::<Horizon>()
            .add_systems(OnExit(GameState::InGame), Horizon::clear)
            .add_systems(
                Update,
                Horizon::stream
                    .before(fog::publish_fog)
                    .run_if(in_state(GameState::InGame))
                    .run_if(resource_exists::<Generator>)
                    .run_if(resource_exists::<HeightMap>)
                    .run_if(resource_exists::<FogBuffer>)
                    .run_if(resource_exists::<SkyLight>)
                    .run_if(resource_exists::<ShaderOptions>),
            );
    }
}

/// The render distance is published only after the interior has filled in.
#[derive(Resource, Default, Debug, Copy, Clone, PartialEq)]
pub struct HorizonCoverage {
    pub distance: f32,
    pub pending: usize,
}

impl HorizonCoverage {
    /// Retreat immediately on a teleport; reveal new landscape gradually.
    fn approach(self, limit: f32, pending: usize, delta: f32) -> Self {
        Self {
            distance: limit.min(self.distance + delta * 960.),
            pending,
        }
    }
}

#[derive(Asset, AsBindGroup, Debug, TypePath, Clone, TypedBuilder)]
struct HorizonMaterial {
    #[uniform(100)]
    overlap: Vec4,
    #[storage(107, read_only)]
    fog: Handle<ShaderBuffer>,
    #[storage(111, read_only)]
    sky: Handle<ShaderBuffer>,
    #[texture(118)]
    #[sampler(119)]
    heights: Handle<Image>,
}

impl Material for HorizonMaterial {
    /// Lower the front edge under the full-resolution terrain.
    fn vertex_shader() -> ShaderRef {
        "shaders/horizon.wesl".into()
    }

    /// Use the same atmosphere and cloud projection as near surfaces.
    fn fragment_shader() -> ShaderRef {
        "shaders/horizon.wesl".into()
    }

    /// Depth-only draws would not have the near clipping and terrain overlap.
    fn enable_prepass() -> bool {
        false
    }

    /// The horizon never casts a coarse shadow into a detailed chunk.
    fn enable_shadows() -> bool {
        false
    }
}

type BuiltTile = (Mesh, HeightPatch);

enum Tile {
    Pending {
        job: Task<TaskOutcome<Option<BuiltTile>>>,
        failures: u8,
    },
    Resident(Entity),
    Retry {
        after: Duration,
        failures: u8,
    },
    /// The tile origin cannot be represented by the terrain generator.
    Unavailable,
}

#[derive(Resource, Default)]
struct Horizon {
    tiles: HashMap<IVec2, Tile>,
    material: Option<Handle<HorizonMaterial>>,
    // Only a fully settled view can skip polling. The fog may still be advancing.
    settled: Option<(Window, f32)>,
}

#[derive(SystemParam, TypedBuilder)]
struct View<'w, 's> {
    anchor: RenderAnchor<'w, 's>,
    settings: Res<'w, ShaderOptions>,
    config: Res<'w, StreamingConfig>,
    time: Res<'w, Time>,
    sky: Res<'w, SkyLight>,
    fog: Res<'w, FogBuffer>,
    materials: ResMut<'w, Assets<HorizonMaterial>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    images: ResMut<'w, Assets<Image>>,
    heights: ResMut<'w, HeightMap>,
    generator: Res<'w, Generator>,
    blocks: Res<'w, Blocks>,
}

/// Two concentric radii avoid churning the farthest tiles as the eye moves.
#[derive(Clone, Copy, PartialEq)]
struct Window {
    eye: Vec2,
    reach: f32,
}

impl Window {
    const EDGE: f32 = DistantTile::SIZE as f32;
    const APRON: f32 = 48.;

    /// Distance to the nearest point on a tile. Center distance misses corners.
    fn distance(&self, key: IVec2) -> f32 {
        let low = key.as_vec2() * Self::EDGE;
        self.eye.distance(self.eye.clamp(low, low + Self::EDGE))
    }

    /// Visit every tile intersecting the requested circle, including the
    /// owner across the origin if a negative eye looks into a positive tile.
    fn candidates(&self) -> impl Iterator<Item = (IVec2, f32)> + '_ {
        let limit = self.reach + Self::APRON;
        let low = ((self.eye - limit) / Self::EDGE).floor().as_ivec2();
        let high = ((self.eye + limit) / Self::EDGE).floor().as_ivec2();
        (low.y..=high.y).flat_map(move |z| {
            (low.x..=high.x).filter_map(move |x| {
                let key = IVec2::new(x, z);
                let distance = self.distance(key);
                (distance <= limit).then_some((key, distance))
            })
        })
    }
}

impl Horizon {
    /// Cancel pending jobs as well as despawning the resident tile entities.
    fn clear(
        mut horizon: ResMut<'_, Self>,
        mut coverage: ResMut<'_, HorizonCoverage>,
    ) {
        // Resident entities have DespawnOnExit. Dropping the handles here also
        // releases the old world's buffers when the render world catches up.
        *horizon = Self::default();
        *coverage = HorizonCoverage::default();
    }

    /// A single material is shared by all tiles. Only a near-radius change
    /// can require editing it between world transitions.
    fn material(&mut self, view: &mut View<'_, '_>) -> Handle<HorizonMaterial> {
        let end = fog::mesh_distance(&view.config);
        let overlap =
            Vec4::new((end - 48.).max(8.), end, view.config.radius as f32, 0.);
        if let Some(handle) = &self.material {
            if view.config.is_changed()
                && let Some(mut material) = view.materials.get_mut(handle)
            {
                material.overlap = overlap;
            }
            return handle.clone();
        }
        tracing::info!(
            "streaming distant terrain for seed {} to {} blocks",
            view.generator.config().seed,
            view.settings.atmosphere.horizon.blocks()
        );
        let handle = view.materials.add(
            HorizonMaterial::builder()
                .overlap(overlap)
                .fog(view.fog.0.clone())
                .sky(view.sky.0.clone())
                .heights(view.heights.image.clone())
                .build(),
        );
        self.material = Some(handle.clone());
        handle
    }

    /// Finish only the tiles still in range, then give the next worker slots
    /// to the closest holes. Never block a simulation or network tick on this work.
    fn stream(
        mut commands: Commands<'_, '_>,
        mut horizon: ResMut<'_, Self>,
        mut coverage: ResMut<'_, HorizonCoverage>,
        mut view: View<'_, '_>,
    ) {
        let reach = view.settings.atmosphere.horizon.blocks() as f32;
        let eye = view.anchor.eye().map(|eye| eye.xz());
        let enabled = eye.is_some() && reach > fog::mesh_distance(&view.config);
        let window = Window {
            eye: eye.unwrap_or_default(),
            reach,
        };
        let changed = view.generator.is_changed() || view.blocks.is_changed();
        // Discard extracted references without announcing a fresh texture upload.
        view.heights.bypass_change_detection().begin_frame();
        if enabled
            && !changed
            && !view.config.is_changed()
            && let Some((last, limit)) = horizon.settled
            && window == last
        {
            let next = coverage.approach(limit, 0, view.time.delta_secs());
            coverage.set_if_neq(next);
            return;
        }
        horizon.settled = None;
        horizon.tiles.retain(|&key, tile| {
            if enabled
                && !changed
                && window.distance(key) <= reach + Window::EDGE
            {
                return true;
            }
            if let Tile::Resident(entity) = tile {
                commands.entity(*entity).try_despawn();
                view.heights.replace(&mut view.images, key, None);
            }
            false
        });
        if !enabled {
            horizon.material = None;
            coverage.set_if_neq(HorizonCoverage::default());
            return;
        }
        let running = horizon.collect(&mut commands, &mut view);
        let (limit, pending) = horizon.schedule(window, running, &view);
        // A job outside the requested circle can still hold a worker slot.
        if pending == 0 && running == 0 {
            horizon.settled = Some((window, limit));
        }
        let next = coverage.approach(limit, pending, view.time.delta_secs());
        coverage.set_if_neq(next);
    }

    /// Apply completed jobs only after the eviction pass has removed obsolete work.
    fn collect(
        &mut self,
        commands: &mut Commands<'_, '_>,
        view: &mut View<'_, '_>,
    ) -> usize {
        let material = self.material(view);
        let mut running = 0;
        for (&key, tile) in &mut self.tiles {
            let Tile::Pending { job, failures } = tile else {
                continue;
            };
            let Some(outcome) = check_ready(job) else {
                running += 1;
                continue;
            };
            *tile = match outcome.value {
                Ok(Some((mesh, patch))) => {
                    view.heights.replace(&mut view.images, key, Some(patch));
                    let base = key.as_vec2() * Window::EDGE;
                    let entity = commands
                        .spawn((
                            Mesh3d(view.meshes.add(mesh)),
                            MeshMaterial3d(material.clone()),
                            Transform::from_xyz(base.x, 0., base.y),
                            NotShadowCaster,
                            DespawnOnExit(GameState::InGame),
                        ))
                        .id();
                    if *failures > 0 {
                        tracing::info!("recovered distant terrain tile {key}");
                    }
                    Tile::Resident(entity)
                },
                Ok(None) => Tile::Unavailable,
                Err(error) => {
                    // Retry after 0.5, 1, 2, 4, 8 and 16 seconds, then probe at
                    // most once per 30 seconds while the same hole remains visible.
                    let delay =
                        Duration::from_millis(500 << (*failures).min(6))
                            .min(Duration::from_secs(30));
                    if *failures == 0 || *failures == 6 {
                        tracing::warn!(
                            "distant terrain failed for {key}, keeping fog and retrying in {delay:?}: {error}"
                        );
                    }
                    Tile::Retry {
                        after: view.time.elapsed().saturating_add(delay),
                        failures: failures.saturating_add(1),
                    }
                },
            };
        }
        running
    }

    /// Include every hole in the visibility limit, even while waiting to retry.
    fn schedule(
        &mut self,
        window: Window,
        running: usize,
        view: &View<'_, '_>,
    ) -> (f32, usize) {
        let mut limit = window.reach;
        let mut pending = 0;
        let mut missing = Vec::new();
        for (key, distance) in window.candidates() {
            match self.tiles.get(&key) {
                Some(Tile::Resident(_)) => continue,
                Some(Tile::Unavailable) => {},
                Some(Tile::Pending { .. }) => pending += 1,
                Some(Tile::Retry { after, failures }) => {
                    pending += 1;
                    if view.time.elapsed() >= *after {
                        missing.push((key, distance, *failures));
                    }
                },
                None => {
                    pending += 1;
                    missing.push((key, distance, 0));
                },
            }
            limit = limit.min((distance - Window::APRON).max(0.));
        }
        missing.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        let workers =
            (AsyncComputeTaskPool::get().thread_num() / 2).clamp(1, 4);
        for (key, _, failures) in
            missing.into_iter().take(workers.saturating_sub(running))
        {
            let generator = Generator(Arc::clone(&view.generator.0));
            let blocks = Arc::clone(&view.blocks.0);
            let job = TaskOutcome::spawn(
                tracing::debug_span!("horizon"),
                move || {
                    mesh::Painter {
                        generator: &generator,
                        blocks: &blocks,
                    }
                    .build(key)
                },
            );
            self.tiles.insert(key, Tile::Pending { job, failures });
        }
        (limit, pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use voxel_render::{FogSettings, HorizonDistance};

    /// Run the actual stream and fog publishers with only one outstanding tile.
    fn window_with_job(result: Result<Option<BuiltTile>, String>) -> App {
        let rules = voxel_assets::ContentRules::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/content"),
        )
        .unwrap();
        let generator =
            Generator::from_settings(&rules.worldgen, &rules.blocks.0, None)
                .unwrap();
        let mut app = App::new();
        let mut images = Assets::<Image>::default();
        let mut options = ShaderOptions::default();
        options.atmosphere.horizon = HorizonDistance::Short;
        app.add_plugins(bevy::app::TaskPoolPlugin::default())
            .insert_resource(generator)
            .insert_resource(rules.blocks)
            .insert_resource(HeightMap::new(&mut images))
            .insert_resource(images)
            .insert_resource(options)
            .insert_resource(SkyLight(Handle::default()))
            .insert_resource(FogBuffer(Handle::default()))
            .init_resource::<Time>()
            .init_resource::<StreamingConfig>()
            .init_resource::<Horizon>()
            .init_resource::<FogSettings>()
            .init_resource::<HorizonCoverage>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<HorizonMaterial>>()
            .add_systems(Update, (Horizon::stream, fog::publish_fog).chain());
        app.finish();
        app.cleanup();
        // Observe initial resource insertion before seeding the resident neighbours.
        app.update();
        let world = app.world_mut();
        world.spawn((GlobalTransform::IDENTITY, voxel_world::StreamingAnchor));
        let window = Window {
            eye: Vec2::ZERO,
            reach: 768.,
        };
        let mut tiles: HashMap<_, _> = window
            .candidates()
            .map(|(key, _)| (key, Tile::Resident(world.spawn_empty().id())))
            .collect();
        let task = AsyncComputeTaskPool::get().spawn(async move {
            TaskOutcome {
                value: result,
                elapsed: Duration::ZERO,
            }
        });
        tiles.insert(
            IVec2::new(2, 0),
            Tile::Pending {
                job: task,
                failures: 0,
            },
        );
        world.resource_mut::<Horizon>().tiles = tiles;
        app
    }

    /// A caught worker error keeps the hole hidden until a successful retry.
    #[test]
    fn stationary_eye_recovers_from_a_failed_job() {
        let mut app = window_with_job(Err("worker error".into()));
        let key = IVec2::new(2, 0);
        let start = Instant::now();
        loop {
            app.update();
            if !matches!(
                app.world().resource::<Horizon>().tiles.get(&key),
                Some(Tile::Pending { .. })
            ) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_millis(100));
        app.update();
        assert!(!matches!(
            app.world().resource::<Horizon>().tiles.get(&key),
            Some(Tile::Pending { .. })
        ));
        assert_eq!(app.world().resource::<HorizonCoverage>().pending, 1);
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs(1));
        app.update();
        assert!(
            (app.world().resource::<FogSettings>().border.end - 464.).abs()
                < 0.01
        );
        assert!(matches!(
            app.world().resource::<Horizon>().tiles.get(&key),
            Some(Tile::Pending { .. })
        ));
        while !matches!(
            app.world().resource::<Horizon>().tiles.get(&key),
            Some(Tile::Resident(_))
        ) {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::yield_now();
            app.update();
        }
        let coverage = *app.world().resource::<HorizonCoverage>();
        assert_eq!(coverage.pending, 0);
        assert!((coverage.distance - 768.).abs() < 0.01);
    }

    /// Prolonged failures saturate the retry counter and still get another
    /// chance after a cooldown without exposing a hole in the landscape.
    #[test]
    fn persistent_failures_wait_for_the_capped_cooldown() {
        let mut app = window_with_job(Err("repeated error".into()));
        let key = IVec2::new(2, 0);
        let mut horizon = app.world_mut().resource_mut::<Horizon>();
        let Some(Tile::Pending { failures, .. }) = horizon.tiles.get_mut(&key)
        else {
            unreachable!("test tile starts pending")
        };
        *failures = u8::MAX;
        let start = Instant::now();
        loop {
            app.update();
            if let Some(Tile::Retry { after, failures }) =
                app.world().resource::<Horizon>().tiles.get(&key)
            {
                assert_eq!(*failures, u8::MAX);
                assert_eq!(*after, Duration::from_secs(30));
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        for elapsed in [29, 1] {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_secs(elapsed));
            app.update();
            let horizon = app.world().resource::<Horizon>();
            let pending =
                matches!(horizon.tiles.get(&key), Some(Tile::Pending { .. }));
            assert_eq!(pending, elapsed == 1);
            let coverage = app.world().resource::<HorizonCoverage>();
            assert_eq!(coverage.pending, 1);
            assert!((coverage.distance - 464.).abs() < 0.01);
        }
    }

    /// Out-of-domain tiles must not spin up workers or dirty the map.
    #[test]
    fn unavailable_tiles_remain_fogged_without_repeated_uploads() {
        let mut app = window_with_job(Ok(None));
        let start = Instant::now();
        loop {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(Duration::from_millis(50));
            app.update();
            if app.world().resource::<HorizonCoverage>().pending == 0 {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        let changed = app.world().resource_ref::<HeightMap>().last_changed();
        for _ in 0..15 {
            app.update();
        }
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs(120));
        app.update();
        assert_eq!(app.world().resource::<HorizonCoverage>().pending, 0);
        assert!(
            (app.world().resource::<FogSettings>().border.end - 464.).abs()
                < 0.01
        );
        assert_eq!(
            app.world().resource_ref::<HeightMap>().last_changed(),
            changed
        );
    }

    /// A diagonal corner can be the nearest missing tile even when its center
    /// is outside the circular view. Exercise both sides of negative edges.
    #[test]
    fn distant_window_covers_every_intersecting_tile() {
        for x in [-513., -256., -0.5, 0., 255.9, 256.] {
            let window = Window {
                eye: Vec2::new(x, -17.),
                reach: 1024.,
            };
            let visible: HashMap<_, _> = window.candidates().collect();
            for z in -10..=10 {
                for x in -10..=10 {
                    let key = IVec2::new(x, z);
                    let d = window.distance(key);
                    if d < window.reach + Window::APRON {
                        assert!(
                            visible.contains_key(&key),
                            "missing {key} at {d}"
                        );
                    }
                }
            }
            assert!(visible.len() < 96);
        }
    }

    /// Opening the far field is gradual; a missing tile can never leave a hole for a frame.
    #[test]
    fn fog_recovers_gradually_and_shrinks_immediately() {
        let a = HorizonCoverage::default().approach(768., 12, 0.25);
        assert!((a.distance - 240.).abs() < f32::EPSILON);
        let b = a.approach(0., 42, 0.01);
        assert_eq!(
            b,
            HorizonCoverage {
                distance: 0.,
                pending: 42
            }
        );
        let c = b.approach(768., 0, 1.);
        assert!((c.distance - 768.).abs() < f32::EPSILON);
    }
}
