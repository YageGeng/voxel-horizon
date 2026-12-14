//! Capture first person looking down, the rear view standing still, a real first-person strike
//! and a third-person walking strike on a fixed-seed test platform.
//! Run with an existing output directory. Add `--frames` for 23 more PNGs at 20 Hz.
//! Success requires all expected PNGs from this run. The showcase times out after 120 seconds.
mod output;

use std::{ffi::OsStr, io, path::PathBuf, time::Duration};

use output::{CaptureMode, Output};

use bevy::{
    ecs::system::SystemParam,
    prelude::*,
    time::TimeUpdateStrategy,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
};
use voxel_assets::Items;
use voxel_core::WorldSeed;
use voxel_game::GamePlugin;
use voxel_player::{
    HandSwing, Inventory, LocalPlayer, Look, OnGround, PhysicsPos, Player,
    PlayerCamera, PlayerSet, PlayerView, Target, Velocity,
};
use voxel_render::CameraEnvironment;
use voxel_world::{ReadVoxels, StreamingConfig, StreamingStats, VoxelWorld};

/// Runs normal gameplay with fixed frame deltas so environmental load cannot change the poses.
fn main() -> AppExit {
    let mut args = std::env::args_os().skip(1);
    let out = args.next().map(PathBuf::from);
    let mode = match args.next().as_deref() {
        None => Some(CaptureMode::Strikes),
        Some(flag) if flag == OsStr::new("--frames") => {
            Some(CaptureMode::Frames)
        },
        _ => None,
    };
    let (Some(out), Some(mode), None) =
        (out.filter(|p| p.is_dir()), mode, args.next())
    else {
        eprintln!("Usage: avatar <existing output directory> [--frames]");
        return AppExit::error();
    };
    let mut app = App::new();
    app.add_plugins(GamePlugin)
        .insert_resource(WorldSeed(20_261_128))
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_secs_f64(1. / 60.),
        ))
        .insert_resource(Output::new(&out, mode))
        .add_systems(
            Update,
            (
                Scene::prepare
                    .run_if(in_state(voxel_core::GameState::InGame))
                    .run_if(not(resource_exists::<Frame>)),
                (Frame::advance, Frame::aim)
                    .chain()
                    .run_if(resource_exists::<Frame>),
            )
                .chain()
                .before(PlayerSet::Input),
        )
        .add_systems(Last, Output::finish.after(bevy::window::ExitSystems));
    // Both strike cameras stay on the showcase platform. Keep distant terrain generation
    // out of the timed framebuffer test, including when it runs on a software adapter.
    app.world_mut().resource_mut::<StreamingConfig>().radius = 4;
    app.add_systems(
        Update,
        Scene::wet_lens
            .run_if(|frame: Option<Res<'_, Frame>>| {
                frame.is_some_and(|frame| frame.0 == 92)
            })
            .after(PlayerSet::Camera),
    )
    .add_systems(Last, Capture::observe.before(Output::finish));
    app.run()
}

/// Native gameplay input over a small showcase platform above the ordinary spawn terrain.
#[derive(SystemParam)]
struct Scene<'w, 's> {
    terrain: VoxelWorld<'w, 's>,
    players: Query<
        'w,
        's,
        (&'static mut PhysicsPos, &'static mut Look),
        With<LocalPlayer>,
    >,
    window: Single<
        'w,
        's,
        (&'static mut Window, &'static mut CursorOptions),
        With<PrimaryWindow>,
    >,
    inventory: Single<'w, 's, &'static mut Inventory, With<LocalPlayer>>,
    items: Res<'w, Items>,
}

/// Frame index is shared by scenario input and end-of-frame readback.
#[derive(Default, Resource)]
struct Frame(u16);

impl Scene<'_, '_> {
    /// Puts still water at the settled rear lens after both ordinary screenshots have been taken.
    fn wet_lens(
        mut terrain: VoxelWorld<'_, '_>,
        camera: Single<'_, '_, &GlobalTransform, With<PlayerCamera>>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let cell = camera.translation().floor().as_ivec3();
        let Some(water) = terrain.registry().block_by_name("water") else {
            tracing::error!("showcase requires water at {cell}");
            exit.write(AppExit::error());
            return;
        };
        let id = terrain.registry().default_state(water);
        if let Err(err) = terrain.set_block(cell, id) {
            tracing::error!("cannot submerge showcase lens at {cell}: {err}");
            exit.write(AppExit::error());
        }
    }

    /// Holds the stone pickaxe in the selected first slot, with blocks in the next three.
    fn stock_hotbar(&mut self) -> Result<(), String> {
        for name in ["horizon:stone_pickaxe", "stone", "oak_planks", "glass"] {
            let item = name
                .parse()
                .ok()
                .and_then(|id| self.items.0.by_name(&id))
                .ok_or_else(|| format!("missing showcase item {name}"))?;
            if !self.inventory.collect_one(item) {
                return Err(format!("no hotbar room for {name}"));
            }
        }
        Ok(())
    }

    /// Creates a narrow strip with a stable mineable wall, preserving the distant landscape.
    fn stage(&mut self) -> Result<(), String> {
        self.stock_hotbar()?;
        let registry = self.terrain.registry();
        let material = |name| {
            registry
                .block_by_name(name)
                .map(|b| registry.default_state(b))
                .ok_or_else(|| format!("missing showcase block {name}"))
        };
        let floor = material("oak_planks")?;
        let wall = material("stone")?;
        let (mut pos, mut look) =
            self.players.single_mut().map_err(|err| err.to_string())?;
        let at = pos.curr.floor().as_ivec3() + 6 * IVec3::Y;
        let set = |world: &mut VoxelWorld<'_, '_>, pos, block| {
            world
                .set_block(pos, block)
                .map(|_| ())
                .map_err(|err| err.to_string())
        };
        for z in -5..=5 {
            for x in -2..=2 {
                set(&mut self.terrain, at + IVec3::new(x, -1, z), floor)?;
            }
        }
        for x in -1..=1 {
            for y in 0..2 {
                set(&mut self.terrain, at + IVec3::new(x, y, 2), wall)?;
            }
        }
        pos.curr = at.as_vec3() + Vec3::new(0.5, 0., 1.69);
        pos.prev = pos.curr;
        look.yaw = std::f32::consts::PI;
        look.pitch = -0.22;
        self.window.0.resolution.set(960., 540.);
        self.window.1.grab_mode = CursorGrabMode::Locked;
        self.window.1.visible = false;
        Ok(())
    }

    /// Edits and teleports once, after the fixed-seed spawn area becomes available.
    fn prepare(
        mut scene: Scene<'_, '_>,
        stats: Res<'_, StreamingStats>,
        mut commands: Commands<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if !stats.initial_done {
            return;
        }
        // The strike scenario starts against the wall.
        match scene.stage() {
            Ok(()) => commands.init_resource::<Frame>(),
            Err(err) => {
                tracing::error!("avatar showcase setup failed: {err}");
                exit.write(AppExit::error());
            },
        }
    }
}
impl Frame {
    const END: u16 = 105;

    const REAR_STRIKE: u16 = 76;

    /// First person looking at the feet, standing still: only the arms may show.
    const LOOK_DOWN: u16 = 47;

    /// The rear view of the avatar standing idle.
    const REAR_IDLE: u16 = 40;

    /// Turns the view 49° the other way from the standing body, which trails the stage's
    /// 180° turn by 50°, for a three-quarter rear capture; then looks down for the first-person capture, then
    /// back at the wall for the strikes.
    fn aim(
        frame: Res<'_, Frame>,
        mut looks: Query<'_, '_, &mut Look, With<LocalPlayer>>,
    ) {
        let (yaw, pitch) = match frame.0 {
            34 => (std::f32::consts::PI - 49f32.to_radians(), -0.22),
            42 => (std::f32::consts::PI, -0.22),
            46 => (std::f32::consts::PI, -1.3),
            49 => (std::f32::consts::PI, -0.22),
            _ => return,
        };
        for mut look in &mut looks {
            look.yaw = yaw;
            look.pitch = pitch;
        }
    }

    /// The fixed rear pose must put the avatar's head over the reticle, against the wall behind.
    fn validate(&self, image: &Image) -> io::Result<()> {
        if self.0 != Self::REAR_STRIKE {
            return Ok(());
        }
        let size = image.size().as_vec2();
        let scale = size.y / 540.;
        // Sample clear of the white HUD lines, referencing the wall in this same frame.
        let patch = |dx: f32| -> io::Result<Vec3> {
            let mut sum = Vec3::ZERO;
            for sx in [-1., 1.] {
                for sy in [-1., 1.] {
                    let at = (size * 0.5 + Vec2::new(sx * dx, sy * 5.) * scale)
                        .round()
                        .as_uvec2();
                    sum += image
                        .get_color_at(at.x, at.y)
                        .map_err(io::Error::other)?
                        .to_srgba()
                        .to_vec3();
                }
            }
            Ok(sum * 0.25)
        };
        let center = patch(8.)?.distance(patch(70.)?);
        // The grainy 32-texel stone alone differs by about 0.11 between the two patches; the
        // avatar's dark head over it measured 0.198.
        if center < 0.15 {
            return Err(io::Error::other(format!(
                "avatar absent from the rear reticle (color distance from wall {center:.3})"
            )));
        }
        Ok(())
    }

    /// Exercises real F5, walking and held left-button input before the player systems run.
    fn advance(
        mut frame: ResMut<'_, Frame>,
        mut keys: ResMut<'_, ButtonInput<KeyCode>>,
        mut mouse: ResMut<'_, ButtonInput<MouseButton>>,
    ) {
        // Hold the last frame while late GPU readbacks arrive.
        frame.0 = (frame.0 + 1).min(Self::END);
        match frame.0 {
            30 | 44 => keys.press(KeyCode::F5),
            31 | 45 => keys.release(KeyCode::F5),
            50 => mouse.press(MouseButton::Left),
            56 => keys.press(KeyCode::KeyS),
            68 => {
                keys.release(KeyCode::KeyS);
                keys.press(KeyCode::F5);
                keys.press(KeyCode::KeyA);
            },
            69 => keys.release(KeyCode::F5),
            // The stroke from frame 68 lasts through the rear strike; releasing first clears the
            // crack, which would darken the wall reference sampled beside the reticle.
            70 => mouse.release(MouseButton::Left),
            83 => keys.release(KeyCode::KeyA),
            97 => keys.press(KeyCode::F5),
            98 => keys.release(KeyCode::F5),
            _ => {},
        }
    }
}

/// Observes the same public state a client HUD can read before recording each real framebuffer.
#[derive(SystemParam)]
struct Capture<'w, 's> {
    target: Res<'w, Target>,
    view: Res<'w, PlayerView>,
    swing: Single<'w, 's, &'static HandSwing, With<LocalPlayer>>,
    time: Res<'w, Time<Virtual>>,
    camera: Query<
        'w,
        's,
        (&'static Transform, &'static CameraEnvironment),
        With<PlayerCamera>,
    >,
    movement: Query<
        'w,
        's,
        (&'static Velocity, &'static OnGround),
        With<LocalPlayer>,
    >,
}

impl Capture<'_, '_> {
    /// Rejects screenshots without a real target, active stroke or sufficient rear-camera clearance.
    fn observe(
        capture: Capture<'_, '_>,
        frame: Option<Res<'_, Frame>>,
        out: Res<'_, Output>,
        mut commands: Commands<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let Some(frame) = frame else {
            return;
        };
        if matches!(frame.0, 94 | 100) {
            let wet = capture
                .camera
                .single()
                .is_ok_and(|(_, environment)| environment.underwater);
            let expected = if frame.0 == 94 {
                PlayerView::Rear
            } else {
                PlayerView::First
            };
            if wet != (frame.0 == 94) || *capture.view != expected {
                tracing::error!(
                    "unexpected camera medium at showcase frame {}, underwater {wet}",
                    frame.0
                );
                exit.write(AppExit::error());
            }
            return;
        }
        let still = match frame.0 {
            Frame::LOOK_DOWN => Some(PlayerView::First),
            Frame::REAR_IDLE => Some(PlayerView::Rear),
            _ => None,
        };
        if let Some(view) = still {
            if *capture.view != view {
                tracing::error!(
                    "invalid showcase frame {}: {:?}",
                    frame.0,
                    *capture.view
                );
                exit.write(AppExit::error());
                return;
            }
            tracing::info!("capturing {:?} standing still", view);
            out.request(&mut commands, frame.0);
            return;
        }
        // Keyframes fall between sequence samples so the window has at most one readback per frame.
        let expected = match frame.0 {
            55 => PlayerView::First,
            Frame::REAR_STRIKE => PlayerView::Rear,
            _ => {
                out.request(&mut commands, frame.0);
                return;
            },
        };
        let distance = capture.camera.single().map_or(0., |(camera, _)| {
            camera.translation.distance(Vec3::Y * Player::EYE_HEIGHT)
        });
        let phase = capture.swing.phase(capture.time.elapsed());
        let walking =
            capture.movement.single().is_ok_and(|(velocity, ground)| {
                ground.0 && velocity.0.xz().length() > 0.5
            });
        if *capture.view != expected
            || capture.target.0.is_none()
            || phase.is_none()
            || expected == PlayerView::Rear && (distance < 3. || !walking)
        {
            tracing::error!(
                "invalid showcase frame {}: {:?}, target {:?}, swing {:?}, rear distance {distance}",
                frame.0,
                *capture.view,
                capture.target.0,
                phase
            );
            exit.write(AppExit::error());
            return;
        }
        tracing::info!(
            "capturing {:?} strike, hand phase {:?}, camera distance {distance}",
            expected,
            phase
        );
        out.request(&mut commands, frame.0);
    }
}
