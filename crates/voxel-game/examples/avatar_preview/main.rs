//! Captures preview screenshots of the player avatar: third-person front, side and back views,
//! walking forward and backward, sprinting, tool swings and swimming, the same body seen
//! from its eyes, a torch held, placed and stored in the off hand, the player model
//! screen, the animation roulette with its config panel, an
//! extra animation and the bow switch.
//!
//! `cargo run -p voxel-game --release --example avatar_preview -- <out-dir> [--fov=60]
//! [--models=<dir> --wear=<id>] [shots...]`
//!
//! `--models` lists the models in a folder and `--wear` puts one of them on from the start.
//!
//! Runs gameplay with fixed frame deltas on a small stage above the fixed-seed spawn. Exits
//! with an error unless every requested PNG was written.

use std::path::PathBuf;
use std::time::Duration;

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use bevy::time::TimeUpdateStrategy;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_assets::Items;
use voxel_avatar::{AvatarLibrary, AvatarRoot};
use voxel_core::{GameState, WorldSeed};
use voxel_game::GamePlugin;
use voxel_player::{
    HotbarSelection, Inventory, Item, LocalPlayer, Look, PhysicsPos, Player,
    PlayerCamera, PlayerSet, PlayerView,
};
use voxel_render::CameraEnvironment;
use voxel_ui::GameSettings;
use voxel_world::{ReadVoxels, StreamingStats, VoxelWorld};

/// Where a shot looks from.
#[derive(Clone, Copy, Debug)]
enum Lens {
    /// Through the player's eyes.
    First,
    /// The game's own rear camera.
    Rear,
    /// A fixed preview camera circling the player by this many degrees from the front.
    Orbit(f32),
}

/// What the player does before the capture.
#[derive(Clone, Copy, Debug)]
enum Act {
    /// Stands still holding hotbar slot `n`.
    Stand(usize),
    /// Walks forward holding slot `n`.
    Walk(usize),
    /// Walks backward holding slot `n`.
    WalkBack(usize),
    /// Sprints forward holding slot `n`.
    Sprint(usize),
    /// Swings at the wall holding slot `n`; captured mid-stroke.
    Swing(usize),
    /// Places a block against the wall.
    Place,
    /// Swims forward in the pool.
    Swim,
    /// Stands looking down at its own body, holding slot `n`.
    LookDown(usize),
    /// Stands holding slot `n` and a torch in the off hand.
    Offhand(usize),
    /// Swings at the wall holding slot `n` and a torch in the off hand.
    SwingOffhand(usize),
    /// Holds the pickaxe and places the off hand's torch on the wall.
    PlaceOff,
    /// Open the inventory with a torch in the off hand.
    OpenInventory,
    /// Opens the player model screen, which turns the camera to face the player.
    ModelScreen,
    /// Opens the animation roulette.
    Roulette,
    /// Opens the roulette and the built-in model's config panel.
    RouletteConfig,
    /// Plays the named extra animation of the built-in model; captured part way through.
    Extra(&'static str),
    /// Stands with the built-in model's bow switched off.
    BowOff,
}

impl Act {
    /// Whether the off hand holds a torch; every other shot starts with it empty.
    const fn torch(self) -> bool {
        matches!(
            self,
            Self::Offhand(_)
                | Self::SwingOffhand(_)
                | Self::PlaceOff
                | Self::OpenInventory
        )
    }
}

/// One screenshot.
#[derive(Clone, Copy, Debug)]
struct Shot {
    name: &'static str,
    lens: Lens,
    act: Act,
}

/// Hotbar slots stocked by [`Stage::stock`].
const PICKAXE: usize = 0;
const AXE: usize = 1;
const SHOVEL: usize = 2;
const STONE: usize = 3;
/// The first unstocked slot keeps the main hand empty for menu shots.
const EMPTY: usize = 4;

/// Every preview, in capture order.
const SHOTS: &[Shot] = &[
    Shot {
        name: "avatar-screen",
        lens: Lens::Rear,
        act: Act::ModelScreen,
    },
    Shot {
        name: "roulette",
        lens: Lens::Rear,
        act: Act::Roulette,
    },
    Shot {
        name: "roulette-config",
        lens: Lens::Rear,
        act: Act::RouletteConfig,
    },
    Shot {
        name: "tp-extra",
        lens: Lens::Orbit(30.),
        act: Act::Extra("extra1"),
    },
    Shot {
        name: "tp-bow-on",
        lens: Lens::Orbit(150.),
        act: Act::Stand(PICKAXE),
    },
    Shot {
        name: "tp-bow-off",
        lens: Lens::Orbit(150.),
        act: Act::BowOff,
    },
    Shot {
        name: "tp-idle-front",
        lens: Lens::Orbit(0.),
        act: Act::Stand(PICKAXE),
    },
    Shot {
        name: "tp-idle-side",
        lens: Lens::Orbit(90.),
        act: Act::Stand(PICKAXE),
    },
    Shot {
        name: "tp-idle-back",
        lens: Lens::Orbit(180.),
        act: Act::Stand(PICKAXE),
    },
    Shot {
        name: "tp-rear-game",
        lens: Lens::Rear,
        act: Act::Stand(PICKAXE),
    },
    Shot {
        name: "tp-walk",
        lens: Lens::Orbit(60.),
        act: Act::Walk(STONE),
    },
    Shot {
        name: "tp-walk-back",
        lens: Lens::Orbit(60.),
        act: Act::WalkBack(STONE),
    },
    Shot {
        name: "tp-sprint",
        lens: Lens::Orbit(60.),
        act: Act::Sprint(PICKAXE),
    },
    Shot {
        name: "tp-pickaxe",
        lens: Lens::Orbit(-65.),
        act: Act::Swing(PICKAXE),
    },
    Shot {
        name: "tp-axe",
        lens: Lens::Orbit(-65.),
        act: Act::Swing(AXE),
    },
    Shot {
        name: "tp-shovel",
        lens: Lens::Orbit(-65.),
        act: Act::Swing(SHOVEL),
    },
    Shot {
        name: "tp-swim",
        lens: Lens::Orbit(60.),
        act: Act::Swim,
    },
    Shot {
        name: "fp-idle",
        lens: Lens::First,
        act: Act::Stand(PICKAXE),
    },
    Shot {
        name: "fp-idle-axe",
        lens: Lens::First,
        act: Act::Stand(AXE),
    },
    Shot {
        name: "tp-idle-axe",
        lens: Lens::Orbit(40.),
        act: Act::Stand(AXE),
    },
    Shot {
        name: "fp-look-down",
        lens: Lens::First,
        act: Act::LookDown(PICKAXE),
    },
    Shot {
        name: "fp-walk",
        lens: Lens::First,
        act: Act::Walk(PICKAXE),
    },
    Shot {
        name: "fp-pickaxe",
        lens: Lens::First,
        act: Act::Swing(PICKAXE),
    },
    Shot {
        name: "fp-axe",
        lens: Lens::First,
        act: Act::Swing(AXE),
    },
    Shot {
        name: "fp-shovel",
        lens: Lens::First,
        act: Act::Swing(SHOVEL),
    },
    Shot {
        name: "fp-place",
        lens: Lens::First,
        act: Act::Place,
    },
    Shot {
        name: "tp-offhand-front",
        lens: Lens::Orbit(0.),
        act: Act::Offhand(PICKAXE),
    },
    Shot {
        name: "tp-offhand-swing",
        lens: Lens::Orbit(65.),
        act: Act::SwingOffhand(PICKAXE),
    },
    // Also shows the HUD's off-hand cell beside the hotbar.
    Shot {
        name: "fp-offhand",
        lens: Lens::First,
        act: Act::Offhand(PICKAXE),
    },
    Shot {
        name: "fp-offhand-place",
        lens: Lens::First,
        act: Act::PlaceOff,
    },
    Shot {
        name: "inventory-offhand",
        lens: Lens::First,
        act: Act::OpenInventory,
    },
];

/// Frames each shot runs before its capture; long enough for walking to reach full stride.
const LEAD: u32 = 40;

/// Frames the freshly built stage runs before the first shot, so the terrain's light field
/// and the sky's light probe are ready even for a shot that captures early.
const WARMUP: u32 = LEAD;

/// Frames left after a capture for its readback to land.
const TAIL: u32 = 12;

/// The requested shots and where they go.
#[derive(Resource)]
struct Plan {
    out: PathBuf,
    shots: Vec<Shot>,
}

/// Progress through the plan: the warm-up frames run, the shot index and the frame within it.
#[derive(Default, Resource)]
struct Progress {
    warmed: u32,
    shot: usize,
    frame: u32,
}

/// The preview stage and the item used for off-hand shots.
#[derive(Resource)]
struct Stage {
    /// The floor cell under the player's start.
    at: IVec3,
    /// The torch the off-hand shots hold.
    torch: Item,
}

/// The free camera used for orbit shots.
#[derive(Component)]
struct PreviewCamera;

/// The preview camera's mutable lens state.
type PreviewLens<'a> = (&'a mut Camera, &'a mut Transform);

/// Selects the preview camera apart from the player.
type PreviewOnly = (With<PreviewCamera>, Without<Player>);

/// Parses the arguments and runs the capture.
fn main() -> AppExit {
    let mut args = std::env::args().skip(1);
    let Some(out) = args.next().map(PathBuf::from).filter(|p| p.is_dir())
    else {
        eprintln!(
            "Usage: avatar_preview <existing output directory> [--fov=<degrees>] [shot names...]"
        );
        return AppExit::error();
    };
    // `--fov=<degrees>` matches a player's own field of view, `--models=<dir>` and
    // `--wear=<id>` choose the model; the rest name shots.
    let (flags, names): (Vec<String>, Vec<String>) =
        args.partition(|a| a.starts_with("--"));
    let flag = |name: &str| {
        flags
            .iter()
            .rev()
            .find_map(|a| a.strip_prefix(name)?.strip_prefix('='))
    };
    let fov = flag("--fov").and_then(|a| a.parse::<f32>().ok());
    let shots: Vec<Shot> = SHOTS
        .iter()
        .filter(|s| names.is_empty() || names.iter().any(|n| n == s.name))
        .copied()
        .collect();
    // Only this run's screenshots may count as written.
    for shot in &shots {
        let stale = out.join(format!("{}.png", shot.name));
        if stale.is_file()
            && let Err(err) = std::fs::remove_file(&stale)
        {
            eprintln!("cannot clear {}: {err}", stale.display());
            return AppExit::error();
        }
    }
    let mut app = App::new();
    app.add_plugins(GamePlugin);
    if let Some(degrees) = fov {
        app.world_mut().resource_mut::<GameSettings>().fov = degrees;
    }
    if let Some(models) = flag("--models") {
        app.insert_resource(AvatarLibrary::new(Some(PathBuf::from(models))));
    }
    if let Some(id) = flag("--wear") {
        app.world_mut().resource_mut::<GameSettings>().avatar.model =
            id.to_owned();
    }
    app.insert_resource(WorldSeed(20_261_128))
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_secs_f64(1. / 60.),
        ))
        .insert_resource(voxel_core::DayTime {
            ticks: voxel_core::DayTime::TUNED,
            advance: false,
        })
        .insert_resource(Plan { out, shots })
        .add_systems(
            Update,
            (
                Stage::build
                    .run_if(in_state(GameState::InGame))
                    .run_if(not(resource_exists::<Stage>)),
                (Progress::step, Progress::drive_avatar)
                    .chain()
                    .run_if(resource_exists::<Stage>),
            )
                .chain()
                .before(PlayerSet::Input),
        )
        .add_systems(
            PostUpdate,
            Progress::frame_camera.run_if(resource_exists::<Stage>),
        )
        .run()
}

impl Stage {
    /// Builds a plank platform with a stone wall ahead and a pool beside it once the spawn
    /// area has streamed in, and stocks the hotbar.
    #[expect(
        clippy::too_many_arguments,
        reason = "one-off setup touching the world, the window and the hotbar"
    )]
    fn build(
        stats: Res<'_, StreamingStats>,
        mut terrain: VoxelWorld<'_, '_>,
        players: Query<'_, '_, &PhysicsPos, With<LocalPlayer>>,
        mut inventory: Single<'_, '_, &mut Inventory, With<LocalPlayer>>,
        items: Res<'_, Items>,
        mut window: Single<
            '_,
            '_,
            (&mut Window, &mut CursorOptions),
            With<PrimaryWindow>,
        >,
        mut commands: Commands<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if !stats.initial_done {
            return;
        }
        let Ok(pos) = players.single() else { return };
        let at = pos.curr.floor().as_ivec3() + 8 * IVec3::Y;
        let registry = terrain.registry();
        let state = |name: &str| registry.state_by_name(name);
        let (Some(planks), Some(stone), Some(water), Some(air)) = (
            state("oak_planks"),
            state("stone"),
            state("water"),
            state("air"),
        ) else {
            tracing::error!("preview stage blocks are missing");
            exit.write(AppExit::error());
            return;
        };
        let mut edits = Vec::new();
        for z in -12..=6 {
            for x in -6..=6 {
                edits.push((at + IVec3::new(x, -1, z), planks));
                for y in 0..4 {
                    edits.push((at + IVec3::new(x, y, z), air));
                }
            }
        }
        // A wall to swing at, two blocks ahead (-Z) of the start.
        for x in -1..=1 {
            for y in 0..3 {
                edits.push((at + IVec3::new(x, y, -2), stone));
            }
        }
        // A pool to the right, two blocks deep.
        for z in -6..=2 {
            for x in 3..=6 {
                for y in -3..=-1 {
                    edits.push((
                        at + IVec3::new(x, y, z),
                        if y == -3 { stone } else { water },
                    ));
                }
            }
        }
        for (cell, block) in edits {
            if let Err(err) = terrain.set_block(cell, block) {
                tracing::error!(
                    "cannot build preview stage at {}: {}",
                    cell,
                    err
                );
                exit.write(AppExit::error());
                return;
            }
        }
        let item = |name: &str| {
            let item = name.parse().ok().and_then(|id| items.0.by_name(&id));
            if item.is_none() {
                tracing::error!("missing preview item {}", name);
            }
            item
        };
        // One of each tool and a stack of stone to place; the torch waits for the off hand.
        let stock = [
            ("horizon:stone_pickaxe", 1),
            ("horizon:stone_axe", 1),
            ("horizon:stone_shovel", 1),
            ("stone", 9),
        ]
        .map(|(name, count)| Some((item(name)?, count)));
        let (Some(stock), Some(torch)) = (
            stock.into_iter().collect::<Option<Vec<_>>>(),
            item("horizon:torch"),
        ) else {
            exit.write(AppExit::error());
            return;
        };
        for (item, count) in stock {
            for _ in 0..count {
                inventory.collect_one(item);
            }
        }
        window.0.resolution.set(1280., 720.);
        window.1.grab_mode = CursorGrabMode::Locked;
        window.1.visible = false;
        commands.spawn((
            Camera3d::default(),
            Camera {
                is_active: false,
                order: 1,
                ..default()
            },
            PreviewCamera,
            CameraEnvironment::bundle(),
        ));
        commands.insert_resource(Self { at, torch });
        commands.init_resource::<Progress>();
        tracing::info!("built avatar preview stage at {}", at);
    }

    /// Where a shot starts: on the platform facing the wall, or afloat in the pool.
    fn start(&self, act: Act) -> Vec3 {
        let base = self.at.as_vec3() + Vec3::new(0.5, 0., 0.5);
        match act {
            Act::Swim => base + Vec3::new(4., -1.6, 1.),
            Act::Walk(_) | Act::Sprint(_) => base + Vec3::new(-3., 0., 5.),
            // Leave room to walk toward the platform's +Z edge through readback.
            Act::WalkBack(_) => base + Vec3::new(-3., 0., 0.),
            Act::Swing(_)
            | Act::Place
            | Act::SwingOffhand(_)
            | Act::PlaceOff => base,
            // Standing shots and menus.
            _ => base + Vec3::new(-3., 0., 2.),
        }
    }
}

impl Progress {
    /// Drives the current shot's input, captures it, and moves on or exits.
    #[expect(
        clippy::too_many_arguments,
        reason = "the scripted player reads and writes most of its state"
    )]
    fn step(
        mut progress: ResMut<'_, Self>,
        plan: Res<'_, Plan>,
        stage: Res<'_, Stage>,
        mut players: Query<
            '_,
            '_,
            (&mut PhysicsPos, &mut Look),
            With<LocalPlayer>,
        >,
        mut keys: ResMut<'_, ButtonInput<KeyCode>>,
        mut mouse: ResMut<'_, ButtonInput<MouseButton>>,
        mut view: ResMut<'_, PlayerView>,
        mut selection: Single<'_, '_, &mut HotbarSelection, With<LocalPlayer>>,
        mut inventory: Single<'_, '_, &mut Inventory, With<LocalPlayer>>,
        primary: Single<'_, '_, Entity, With<PrimaryWindow>>,
        mut typed: MessageWriter<'_, KeyboardInput>,
        mut commands: Commands<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        if progress.warmed < WARMUP {
            progress.warmed += 1;
            return;
        }
        let Some(&shot) = plan.shots.get(progress.shot) else {
            let missing: Vec<_> = plan
                .shots
                .iter()
                .filter(|s| !plan.out.join(format!("{}.png", s.name)).is_file())
                .map(|s| s.name)
                .collect();
            if missing.is_empty() {
                tracing::info!("wrote {} avatar previews", plan.shots.len());
                exit.write(AppExit::Success);
            } else {
                tracing::error!("avatar previews missing: {:?}", missing);
                exit.write(AppExit::error());
            }
            return;
        };
        let frame = progress.frame;
        progress.frame += 1;
        let Ok((mut pos, mut look)) = players.single_mut() else {
            return;
        };
        if frame == 0 {
            keys.reset_all();
            mouse.reset_all();
            pos.curr = stage.start(shot.act);
            pos.prev = pos.curr;
            look.yaw = 0.;
            look.pitch = match shot.act {
                Act::Swing(_)
                | Act::Place
                | Act::SwingOffhand(_)
                | Act::PlaceOff => -0.15,
                Act::LookDown(_) => -1.1,
                _ => -0.05,
            };
            *view = match shot.lens {
                Lens::First => PlayerView::First,
                Lens::Rear | Lens::Orbit(_) => PlayerView::Rear,
            };
            let slot = match shot.act {
                Act::Stand(n)
                | Act::LookDown(n)
                | Act::Walk(n)
                | Act::WalkBack(n)
                | Act::Sprint(n)
                | Act::Swing(n)
                | Act::Offhand(n)
                | Act::SwingOffhand(n) => n,
                Act::Place => STONE,
                Act::Swim | Act::PlaceOff | Act::OpenInventory => PICKAXE,
                _ => EMPTY,
            };
            // Reset the off hand between shots, including after placing a torch.
            inventory
                .slots
                .take(Inventory::OFFHAND, voxel_player::TransferAmount::Stack);
            if shot.act.torch() {
                inventory.slots.insert_within(
                    Inventory::OFFHAND..Inventory::OFFHAND + 1,
                    voxel_player::ItemStack::new(stage.torch, 16),
                );
            }
            if let Some(chosen) = HotbarSelection::new(slot) {
                **selection = chosen;
            }
        }
        // Walking starts at once. Strokes are captured at impact: half of the 300 ms
        // `HandSwing` period is 9 frames at 60 Hz.
        let capture = match shot.act {
            Act::Swing(_) | Act::SwingOffhand(_) => LEAD + 9,
            Act::Place | Act::PlaceOff => LEAD + 5,
            _ => LEAD,
        };
        let window = *primary;
        let mut key = |key_code: KeyCode, character: &str, state| {
            typed.write(KeyboardInput {
                key_code,
                logical_key: Key::Character(character.into()),
                state,
                text: None,
                repeat: false,
                window,
            });
        };
        // Escape in the world opens Settings; dismiss only a screen that actually exists.
        let screen = matches!(
            shot.act,
            Act::ModelScreen | Act::Roulette | Act::RouletteConfig
        );
        if frame + 2 == capture + TAIL
            && (screen || matches!(shot.act, Act::OpenInventory))
        {
            key(KeyCode::Escape, "", ButtonState::Pressed);
        }
        if frame + 1 == capture + TAIL {
            key(KeyCode::Escape, "", ButtonState::Released);
        }
        match shot.act {
            Act::Walk(_) | Act::Swim if frame == 1 => keys.press(KeyCode::KeyW),
            Act::WalkBack(_) if frame == 1 => keys.press(KeyCode::KeyS),
            Act::Sprint(_) if frame == 1 => {
                keys.press(KeyCode::KeyW);
                keys.press(KeyCode::ControlLeft);
            },
            Act::Swing(_) | Act::SwingOffhand(_) if frame == LEAD => {
                mouse.press(MouseButton::Left)
            },
            Act::Place | Act::PlaceOff if frame == LEAD => {
                mouse.press(MouseButton::Right)
            },
            // The menu toggles on a press the input systems see next frame.
            Act::OpenInventory if frame == 1 => {
                key(KeyCode::KeyE, "e", ButtonState::Pressed);
            },
            Act::ModelScreen if frame == 1 => keys.press(KeyCode::KeyY),
            Act::Roulette | Act::RouletteConfig if frame == 1 => {
                keys.press(KeyCode::KeyZ);
            },
            Act::OpenInventory if frame == 2 => {
                key(KeyCode::KeyE, "e", ButtonState::Released);
            },
            _ => {},
        }
        if frame == capture {
            let path = plan.out.join(format!("{}.png", shot.name));
            tracing::info!("capturing avatar preview {}", shot.name);
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
        }
        if frame >= capture + TAIL {
            progress.shot += 1;
            progress.frame = 0;
        }
    }

    /// Acts on the worn model for the shots that need it, the frame after the shot starts:
    /// plays an extra animation, switches the bow off, or opens the config panel.
    fn drive_avatar(
        progress: Res<'_, Self>,
        plan: Res<'_, Plan>,
        players: Query<'_, '_, Entity, With<LocalPlayer>>,
        mut roots: Query<'_, '_, (&ChildOf, &mut AvatarRoot)>,
        names: Query<'_, '_, (Entity, &Name)>,
        mut commands: Commands<'_, '_>,
    ) {
        let Some(shot) = plan.shots.get(progress.shot) else {
            return;
        };
        let Ok(player) = players.single() else {
            return;
        };
        let Some((_, mut root)) = roots
            .iter_mut()
            .find(|(parent, _)| parent.parent() == player)
        else {
            return;
        };
        let animator = root.animator_mut();
        // The bow follows its switch every frame; other shots keep it on.
        let bow = if matches!(shot.act, Act::BowOff) {
            0.
        } else {
            1.
        };
        animator.set_variable("v.roaming.red_bow_headdress", bow);
        match (shot.act, progress.frame) {
            (Act::Extra(name), 2) => {
                animator.play_extra(name);
            },
            (Act::RouletteConfig, 6) => {
                let slot = names
                    .iter()
                    .find(|(_, name)| name.as_str() == "Roulette slot 0");
                if let Some((entity, _)) = slot {
                    commands.trigger(bevy::ui_widgets::Activate { entity });
                }
            },
            _ => {},
        }
    }

    /// Activates the preview camera for orbit shots and frames the player from the shot's angle.
    fn frame_camera(
        progress: Res<'_, Self>,
        plan: Res<'_, Plan>,
        players: Query<
            '_,
            '_,
            &Transform,
            (With<LocalPlayer>, Without<PreviewCamera>),
        >,
        mut preview: Query<'_, '_, PreviewLens<'_>, PreviewOnly>,
        mut player_cameras: Query<
            '_,
            '_,
            &mut Camera,
            (With<PlayerCamera>, Without<PreviewCamera>),
        >,
    ) {
        let Some(shot) = plan.shots.get(progress.shot) else {
            return;
        };
        let orbit = match shot.lens {
            Lens::Orbit(degrees) => Some(degrees.to_radians()),
            Lens::First | Lens::Rear => None,
        };
        for mut camera in &mut player_cameras {
            // Only a real switch marks the camera changed.
            if camera.is_active != orbit.is_none() {
                camera.is_active = orbit.is_none();
            }
        }
        let (Ok(feet), Ok((mut camera, mut transform))) =
            (players.single(), preview.single_mut())
        else {
            return;
        };
        if camera.is_active != orbit.is_some() {
            camera.is_active = orbit.is_some();
        }
        if let Some(angle) = orbit {
            // The player faces -Z; angle 0 looks at its face, PI at its back.
            let target = feet.translation + Vec3::Y * 1.0;
            // A swimmer floats low; keep the lens above the surface.
            let lift = if matches!(shot.act, Act::Swim) {
                1.6
            } else {
                0.35
            };
            let offset =
                Quat::from_rotation_y(angle) * Vec3::new(0., lift, -3.4);
            *transform = Transform::from_translation(target + offset)
                .looking_at(target, Vec3::Y);
        }
    }
}
