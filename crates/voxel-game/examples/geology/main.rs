//! Photograph the same natural outcrops and mineral clues in two real game modes.
//! Set GEOLOGY_PROFILE to high or classic. The manifests live beside the seven PNGs.
use std::{
    fs, io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bevy::{
    camera::Exposure,
    ecs::system::SystemParam,
    prelude::*,
    render::{
        renderer::{RenderAdapter, RenderAdapterInfo, RenderDevice},
        view::screenshot::{Screenshot, ScreenshotCaptured},
    },
    window::PrimaryWindow,
    winit::WinitSettings,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use typed_builder::TypedBuilder;
use voxel_assets::BlockTextures;
use voxel_avatar::HidePlayerAvatar;
use voxel_block::BlockId;
use voxel_core::{DayTime, GameState, WeatherKind, WorldSeed};
use voxel_game::GamePlugin;
use voxel_player::{
    ExploredMap, LocalPlayer, Look, MapProjection, PhysicsPos, Player,
    PlayerCamera, PlayerSet, Target,
};
use voxel_render::{ShaderOptions, ShaderProfile};
use voxel_scene::{HorizonCoverage, StreamingQueues, WeatherPreset};
use voxel_world::{
    FluidTicks, ReadVoxels, RemoteWorld, StreamingAnchor, StreamingConfig,
    VoxelReader, VoxelWorld,
};

/// Every photograph belongs to a single transient world.
#[derive(Deserialize, Resource)]
struct Route {
    seed: i32,
    shots: Vec<Shot>,
}

/// Eye and aim are in world space. Only the listed occluders may be excavated.
#[derive(Clone, Deserialize, Serialize, TypedBuilder)]
struct Shot {
    name: String,
    ticks: u64,
    view: [[f32; 3]; 2],
    cut: Vec<[i32; 3]>,
}

impl Shot {
    /// Use floor so the target cell is correct on both sides of the origin.
    fn target(&self) -> IVec3 {
        Vec3::from_array(self.view[1]).floor().as_ivec3()
    }
}

/// A pose is held until its own readback has reached disk.
#[derive(Default, PartialEq)]
enum Stage {
    #[default]
    Arriving,
    Streaming,
    Settling(u32),
    Readback(Value),
}

/// Preserve the exact f32 route alongside measurements from the rendered frame.
#[derive(Serialize)]
struct Photograph {
    #[serde(flatten)]
    shot: Shot,
    #[serde(flatten)]
    observed: Value,
    resolution: [u32; 2],
}

/// Keep the itinerary separate from the observations actually written to disk.
#[derive(Resource, Serialize, TypedBuilder)]
struct Album {
    seed: i32,
    mode: String,
    #[builder(default)]
    adapter: Value,
    #[builder(default)]
    shots: Vec<Photograph>,
    #[serde(skip)]
    output: PathBuf,
    #[serde(skip)]
    #[builder(default)]
    stage: Stage,
    // The runner consumes the app, so keep the result alive outside its ECS world.
    #[serde(skip)]
    #[builder(default, setter(skip))]
    completed: Arc<AtomicBool>,
}

/// Only the player camera that owns the current stream can certify a frame.
type ActiveLens<'w, 's> = Single<
    'w,
    's,
    (&'static GlobalTransform, Ref<'static, Exposure>),
    (With<PlayerCamera>, With<StreamingAnchor>),
>;

/// Inspect the real player lens, selection, map and rendering queues together.
#[derive(SystemParam, TypedBuilder)]
struct Scene<'w, 's> {
    eye: ActiveLens<'w, 's>,
    queues: StreamingQueues<'w, 's>,
    horizon: Res<'w, HorizonCoverage>,
    fluids: Res<'w, FluidTicks>,
    map: Res<'w, ExploredMap>,
    selection: Res<'w, Target>,
    world: VoxelReader<'w, 's>,
    options: Res<'w, ShaderOptions>,
    streaming: Res<'w, StreamingConfig>,
    day: Res<'w, DayTime>,
}

impl Scene<'_, '_> {
    /// Reject a moving exposure as well as work that can still alter the frame.
    fn settled(&self) -> bool {
        let (camera, exposure) = &*self.eye;
        let eye = camera.translation().floor().as_ivec3();
        self.horizon.pending == 0
            && self.horizon.distance
                >= self.options.atmosphere.horizon.blocks() as f32
            && self.queues.generation() == (0, 0)
            && self.queues.mesh() == (0, 0)
            && !self.fluids.pending_near(eye, 64)
            && !exposure.is_changed()
    }

    /// Capture live world data while the screenshot still refers to this camera.
    fn observe(&self, shot: &Shot) -> Result<Value> {
        let (camera, exposure) = &*self.eye;
        let selected = self.selection.0;
        let state = self.world.block(shot.target()).ok_or("target unloaded")?;
        // The clue close-ups must hit the actual model, never just its supporting block.
        if matches!(shot.name.as_str(), "nugget" | "pebble")
            && selected.is_none_or(|hit| {
                hit.cell != shot.target() || hit.owner.state() != state
            })
        {
            return Err(format!("unexpected selection {selected:?}").into());
        }
        let [eye, target] = shot.view.map(Vec3::from_array);
        let direction = camera.forward().as_vec3();
        if self.day.ticks != shot.ticks
            || camera.translation().distance(eye) > 0.001
            || direction.distance((target - eye).normalize()) > 0.001
        {
            return Err("the camera or sun drifted from its route".into());
        }
        let blocks = self.world.registry();
        Ok(json!({
            "file": format!("{}.png", shot.name), "weather": "clear",
            "target": shot.target().to_array(), "state": blocks.state_name(state),
            "eye": camera.translation().to_array(), "direction": direction.to_array(),
            "selection": selected.map(|hit| json!({
                "cell": hit.cell.to_array(), "state": blocks.state_name(hit.owner.state())
            })),
            "map_tiles": self.map.stats().tiles, "exposure_ev100": exposure.ev100,
            "radius_chunks": self.streaming.radius,
            "horizon_blocks": self.options.atmosphere.horizon.blocks(),
            "horizon_coverage": self.horizon.distance,
        }))
    }
}

impl Album {
    // At six chunks the 96..144 block overlap crosses the handover view.
    const RADIUS: i32 = 6;
    const SETTLE_FRAMES: u32 = 32;

    /// Require this run's successful manifest write even if the window closed normally.
    fn run(self, app: &mut App) -> AppExit {
        let completed = Arc::clone(&self.completed);
        let exit = app
            .insert_resource(self)
            .add_systems(Last, Self::finish)
            .run();
        if exit.is_success() && !completed.load(Ordering::Acquire) {
            tracing::error!("geology tour stopped before writing the manifest");
            return AppExit::error();
        }
        exit
    }

    /// Read the physical image descriptors before render-only assets leave the main world.
    fn hardware(
        mut album: ResMut<'_, Self>,
        info: Res<'_, RenderAdapterInfo>,
        adapter: Res<'_, RenderAdapter>,
        device: Res<'_, RenderDevice>,
        textures: Res<'_, BlockTextures>,
        images: Res<'_, Assets<Image>>,
    ) -> Result {
        let mut layers = Vec::new();
        for handle in
            std::iter::once(&textures.array).chain(&textures.extra_array)
        {
            let image =
                images.get(handle).ok_or("missing block texture page")?;
            layers.push(image.texture_descriptor.size.depth_or_array_layers);
        }
        album.adapter = json!({
            "name": info.name, "backend": format!("{:?}", info.backend),
            "driver": info.driver, "driver_info": info.driver_info,
            "max_texture_array_layers": adapter.limits().max_texture_array_layers,
            "device_max_texture_array_layers": device.limits().max_texture_array_layers,
            "logical_layers": textures.layer_animations.len(),
            "page_layers": layers,
        });
        tracing::info!("geology capture on {}", album.adapter);
        Ok(())
    }

    /// Keep the gameplay ray and map on the same pose as the first-person camera.
    fn aim(
        mut album: ResMut<'_, Self>,
        route: Res<'_, Route>,
        mut day: ResMut<'_, DayTime>,
        mut player: Single<
            '_,
            '_,
            (&mut PhysicsPos, &mut Look),
            With<LocalPlayer>,
        >,
        mut world: VoxelWorld<'_, '_>,
        mut map: ResMut<'_, ExploredMap>,
    ) -> Result {
        let Some(shot) = route.shots.get(album.shots.len()) else {
            return Ok(());
        };
        let [eye, target] = shot.view.map(Vec3::from_array);
        let (position, look) = &mut *player;
        let feet = eye - Vec3::Y * Player::EYE_HEIGHT;
        position.prev = feet;
        position.curr = feet;
        let dir = (target - eye).normalize();
        look.yaw = (-dir.x).atan2(-dir.z);
        look.pitch = dir.y.asin();
        if album.stage != Stage::Arriving {
            return Ok(());
        }
        day.ticks = shot.ticks;
        if world.block(shot.target()).is_none()
            || shot
                .cut
                .iter()
                .any(|&p| world.block(IVec3::from_array(p)).is_none())
        {
            return Ok(());
        }
        // Never place even a light. Excavate once, after every affected slice is resident.
        for &cell in &shot.cut {
            world.set_block(IVec3::from_array(cell), BlockId::AIR)?;
        }
        map.clear();
        album.stage = Stage::Streaming;
        tracing::info!(
            "{} at {:?}, removed {} occluders",
            shot.name,
            shot.view,
            shot.cut.len()
        );
        Ok(())
    }

    /// Supply the HUD's usual projection with the settled local columns instead of network tickets.
    fn project(album: Res<'_, Self>, mut projection: MapProjection<'_, '_>) {
        if matches!(album.stage, Stage::Settling(_)) {
            // Each pose has a fresh map. Only complete stacks with biome metadata are projected.
            projection.advance(|_| Some(1));
        }
    }

    /// Require the same idle queues, nearby water and exposure settle time as landscape photos.
    fn capture(
        mut album: ResMut<'_, Self>,
        route: Res<'_, Route>,
        scene: Scene<'_, '_>,
        mut commands: Commands<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let Some(shot) = route.shots.get(album.shots.len()) else {
            return;
        };
        if matches!(album.stage, Stage::Arriving | Stage::Readback(_)) {
            return;
        }
        if !scene.settled() {
            album.stage = Stage::Streaming;
            return;
        }
        let Stage::Settling(frames) = &mut album.stage else {
            album.stage = Stage::Settling(0);
            return;
        };
        let map = scene.map.stats();
        if map.tiles == 0 || map.running != 0 || map.queued != 0 {
            return;
        }
        *frames += 1;
        if *frames < Self::SETTLE_FRAMES {
            return;
        }

        match scene.observe(shot) {
            Ok(record) => {
                album.stage = Stage::Readback(record);
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(Self::save);
            },
            Err(error) => {
                tracing::error!("invalid {} frame: {error}", shot.name);
                exit.write(AppExit::error());
            },
        }
    }

    /// Save opaque pixels and advance the route only after a successful window readback.
    fn save(
        mut event: On<'_, '_, ScreenshotCaptured>,
        mut album: ResMut<'_, Self>,
        route: Res<'_, Route>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let Some(shot) = route.shots.get(album.shots.len()) else {
            return;
        };
        let path = album.output.join(format!("{}.png", shot.name));
        let Stage::Readback(observed) = std::mem::take(&mut album.stage) else {
            tracing::error!("unexpected screenshot for {}", shot.name);
            exit.write(AppExit::error());
            return;
        };
        let image = std::mem::take(&mut event.image);
        let resolution = image.size().to_array();
        let saved = image
            .try_into_dynamic()
            .map_err(io::Error::other)
            .and_then(|pixels| {
                pixels.into_rgb8().save(&path).map_err(io::Error::other)
            });
        if let Err(error) = saved {
            tracing::error!("failed to save {}: {error}", path.display());
            exit.write(AppExit::error());
            return;
        }
        tracing::info!("saved {}", path.display());
        album.shots.push(Photograph {
            shot: shot.clone(),
            observed,
            resolution,
        });
    }

    /// Publish a complete manifest only after the last observer has confirmed its PNG.
    fn finish(
        album: Res<'_, Self>,
        route: Res<'_, Route>,
        time: Res<'_, Time<Real>>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if time.elapsed_secs() > 600. {
            tracing::error!(
                "geology tour timed out after {} captures",
                album.shots.len()
            );
            exit.write(AppExit::error());
        } else if album.shots.len() == route.shots.len() {
            let path = album.output.join("manifest.json");
            let result = serde_json::to_vec_pretty(&*album)
                .map_err(io::Error::other)
                .and_then(|json| fs::write(&path, json));
            if let Err(error) = result {
                tracing::error!("failed to write {}: {error}", path.display());
                exit.write(AppExit::error());
            } else {
                // Neither a stale file nor a completed readback certifies this album.
                album.completed.store(true, Ordering::Release);
                tracing::info!("finished {}", path.display());
                exit.write(AppExit::Success);
            }
        }
    }
}

/// Launch the normal game plugins without opening a save or contacting a server.
fn main() -> AppExit {
    let route: Route = serde_json::from_str(include_str!("route.json"))
        .expect("valid geology route");
    let mode =
        std::env::var("GEOLOGY_PROFILE").unwrap_or_else(|_| "high".into());
    let options = match mode.as_str() {
        "high" => ShaderProfile::High.options(),
        "classic" => ShaderOptions::classic(),
        _ => {
            eprintln!("GEOLOGY_PROFILE must be high or classic");
            return AppExit::error();
        },
    };
    let output = PathBuf::from("target/geology/shots").join(&mode);
    if let Err(error) = fs::create_dir_all(&output) {
        eprintln!("cannot create {}: {error}", output.display());
        return AppExit::error();
    }
    // An interrupted replay must never leave an old manifest certifying a partial album.
    if let Err(error) = fs::remove_file(output.join("manifest.json"))
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!("cannot retire the old manifest: {error}");
        return AppExit::error();
    }
    let album = Album::builder()
        .mode(mode)
        .output(output)
        .seed(route.seed)
        .build();
    let streaming = StreamingConfig::builder()
        .radius(Album::RADIUS)
        .max_in_flight(348)
        .mesh_swaps_per_frame(96)
        .build();
    let mut app = App::new();
    app.add_plugins(GamePlugin)
        .insert_resource(WorldSeed(route.seed))
        .insert_resource(route)
        .insert_resource(options)
        .insert_resource(streaming)
        .insert_resource(HidePlayerAvatar)
        .insert_resource(WeatherPreset(Some(WeatherKind::Clear)))
        .insert_resource(WinitSettings::continuous())
        .insert_resource(DayTime {
            ticks: DayTime::TUNED,
            advance: false,
        });
    // The normal minimap and the absence of a starter chest are both selected at
    // mirror entry. Scope that marker to OnEnter, before any local streaming or edits.
    app.add_systems(
        OnTransition {
            exited: GameState::Loading,
            entered: GameState::InGame,
        },
        |mut commands: Commands<'_, '_>| commands.insert_resource(RemoteWorld),
    )
    .add_systems(
        StateTransition,
        (|mut commands: Commands<'_, '_>| {
            commands.remove_resource::<RemoteWorld>()
        })
        .after(EnterSchedules::<GameState>::default())
        .run_if(resource_exists::<RemoteWorld>),
    );
    app.add_systems(
        Startup,
        |mut window: Single<'_, '_, &mut Window, With<PrimaryWindow>>| {
            // Fix physical pixels regardless of the compositor's scale factor.
            window.resolution.set_physical_resolution(1920, 1080);
        },
    )
    .add_systems(
        Update,
        Album::aim
            .after(PlayerSet::Input)
            .before(PlayerSet::Camera)
            .run_if(in_state(GameState::InGame)),
    )
    .add_systems(
        PostUpdate,
        Album::project.run_if(in_state(GameState::InGame)),
    )
    .add_systems(
        Last,
        // The manifest must follow this frame's capture requests.
        (
            Album::hardware.run_if(resource_added::<BlockTextures>),
            Album::capture.run_if(in_state(GameState::InGame)),
        )
            .chain()
            .before(Album::finish),
    );
    album.run(&mut app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, path::Path};
    use voxel_assets::ContentRules;
    use voxel_chunk::ChunkPos;
    use voxel_physics::Ray;
    use voxel_world::Generator;

    /// A normal early close must not certify a partial run, even if an old manifest exists.
    #[test]
    fn early_close_requires_a_new_manifest() {
        let dir = std::env::temp_dir()
            .join(format!("vh-geology-album-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("manifest.json");
        fs::write(&path, b"stale").unwrap();
        let record = |complete| {
            let mut route: Route =
                serde_json::from_str(include_str!("route.json")).unwrap();
            if complete {
                // A zero-stop route exercises the real final JSON write without a GPU.
                route.shots.clear();
            }
            let mut app = App::new();
            app.init_resource::<Time<Real>>().insert_resource(route);
            app.world_mut().write_message(AppExit::Success);
            Album::builder()
                .seed(1)
                .mode("test".into())
                .output(dir.clone())
                .build()
                .run(&mut app)
        };
        assert!(record(false).is_error());
        assert_eq!(fs::read(&path).unwrap(), b"stale");
        assert!(record(true).is_success());
        let manifest: Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(manifest.get("mode"), Some(&json!("test")));
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(record(true).is_error());
        fs::remove_dir_all(dir).unwrap();
    }

    /// Replay the shipped pack, including vein winners, surface clues and the untouched section.
    #[test]
    fn natural_geology_route() {
        let Route { seed, shots } =
            serde_json::from_str(include_str!("route.json"))
                .expect("valid geology route");
        assert_eq!(shots.len(), 7);
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .expect("default content");
        let blocks = &rules.blocks.0;
        let terrain = Generator::from_settings(
            &rules.worldgen,
            blocks,
            Some(WorldSeed(seed)),
        )
        .expect("shipped geology");
        let mut chunks = BTreeMap::new();
        let mut read = |cell| {
            let (pos, local) = ChunkPos::from_world(cell);
            chunks
                .entry(pos)
                .or_insert_with(|| terrain.generate(pos))
                .get(local)
        };
        // Check the first visible model, including sub-block clues. A valid ore
        // behind the wrong wall would be poor evidence even at the right coordinates.
        for shot in &shots {
            let [origin, target] = shot.view.map(Vec3::from_array);
            let ray = Ray {
                origin,
                dir: target - origin,
            };
            let hit = ray.cast_boxes(ray.dir.length() + 0.01, |cell| {
                if shot.cut.contains(&cell.to_array()) {
                    return &[];
                }
                let state = blocks.state(read(cell));
                blocks.selection_at(state, cell, || {
                    blocks.state(read(cell - IVec3::Y)).snow_cover
                })
            });
            assert_eq!(
                hit.map(|h| h.cell),
                Some(shot.target()),
                "{}",
                shot.name
            );
            for &p in &shot.cut {
                let id = read(IVec3::from_array(p));
                let name = blocks.block_of(id).name.path();
                assert!(
                    matches!(name, "veloren_grass" | "veloren_earth")
                        || name.ends_with("_raw"),
                    "unexpected cut at {p:?}: {name}"
                );
            }
        }
        let mut sample = |cell| blocks.block_of(read(cell)).name.path();
        let find = |name| {
            shots
                .iter()
                .find(|shot| shot.name == name)
                .expect("missing view")
        };
        let nugget = find("nugget").target();
        let section = find("section");
        let target_ore = section.target().to_array();
        let cut_cells = &section.cut;
        assert!(!cut_cells.is_empty());
        assert!(cut_cells.iter().all(|p| p != &target_ore));
        assert_eq!(nugget - section.target(), IVec3::Y * 6);
        assert!(cut_cells.contains(&(section.target() - IVec3::X).to_array()));
        assert!(cut_cells.iter().all(|p| p[0] < nugget.x));
        let nugget_mineral = sample(nugget)
            .strip_prefix("ground_")
            .and_then(|name| name.strip_suffix("_nugget"))
            .expect("natural nugget");
        let exposed_mineral = sample(section.target())
            .strip_prefix("ore_")
            .expect("natural ore");
        assert_eq!(nugget_mineral, exposed_mineral);
        let pebble = find("pebble").target();
        let pebble_rock = sample(pebble)
            .strip_prefix("loose_")
            .expect("natural loose rock");
        let local_rock = sample(pebble - IVec3::Y)
            .strip_suffix("_raw")
            .expect("local bedrock");
        assert_eq!(pebble_rock, local_rock);
        assert_eq!(sample(pebble - IVec3::Z), sample(pebble - IVec3::Y));
        let cave = find("cave").target();
        assert!(sample(cave).starts_with("ore_"));
        // The natural passage already exposes this side before opening its skylight.
        assert_eq!(sample(cave - IVec3::X), "air");
        assert_ne!(sample(cave - IVec3::X + 5 * IVec3::Y), "air");
        let cliff = find("cliff").target();
        assert_eq!(sample(cliff), "gneiss_raw");
        assert_eq!(sample(cliff + IVec3::Z + IVec3::Y), "basalt_raw");
        let mesa = find("terracotta").target();
        assert!(sample(mesa).ends_with("_terracotta"));
        assert_eq!(sample(mesa + IVec3::new(0, -18, 12)), "limestone_raw");
        let handover = find("handover");
        assert_eq!(sample(handover.target()), "marble_raw");
        assert_eq!(
            sample(handover.target() - 12 * IVec3::X + 23 * IVec3::Y),
            "limestone_raw"
        );
        // The two landscape targets lie inside the six-chunk near/far overlap.
        for shot in [handover, find("terracotta")] {
            let [eye, target] = shot.view.map(Vec3::from_array);
            assert!((96.0..144.0).contains(&eye.xz().distance(target.xz())));
        }
    }
}
