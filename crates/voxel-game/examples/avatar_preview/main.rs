//! Captures preview screenshots of the player avatar: third-person front, side and back views,
//! walking forward and backward, sprinting, tool swings and swimming, the same body seen
//! from its eyes, a torch held, placed and stored in the off hand, loose stones picked up
//! and held, the player model screen, the animation roulette with its config panel, an
//! extra animation and the bow switch.
//!
//! `cargo run -p voxel-game --release --example avatar_preview -- <out-dir> [--fov=60]
//! [--models=<dir> --wear=<id>] [shots...]`
//!
//! `--models` lists the models in a folder and `--wear` puts one of them on from the start.
//!
//! Runs gameplay with fixed frame deltas on a small stage above the fixed-seed spawn. Exits
//! with an error unless every requested PNG was written.

mod knapping;

use knapping::KnapDriver;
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
use voxel_block::BlockId;
use voxel_game::GamePlugin;
use voxel_player::{
    HotbarSelection, Inventory, Item, LocalPlayer, Look, PhysicsPos, Player,
    PlayerCamera, PlayerSet, PlayerView,
};
use voxel_render::CameraEnvironment;
use voxel_state::{GameState, WorldSeed};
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
    /// Looks down at a rock and a flint lying beside the player's feet.
    Stones,
    /// Picks up the rock; captured as the hand reaches.
    PickUp,
    /// Stands holding flint in both hands.
    Flint,
    /// Opens the inventory with a torch in the off hand and flint and rock in the bag.
    OpenInventory,
    /// Holds flint in both hands under the open sky, where the knapping hint shows.
    KnapHint,
    /// Right-clicks the sky and shows the recipe list.
    KnapPicker,
    /// Picks the first recipe with half the flake knocked off.
    KnapHalf,
    /// As [`Act::KnapHalf`], captured as a blow lands.
    KnapStrike,
    /// As [`Act::KnapHalf`], seen by the orbit camera in the rear view.
    KnapThird,
    /// Finishes a flake and opens the inventory to show the result.
    KnapDone,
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
    /// Whether the shot knaps, holding flint in both hands with the eyes on the sky.
    const fn knaps(self) -> bool {
        matches!(
            self,
            Self::KnapHint
                | Self::KnapPicker
                | Self::KnapHalf
                | Self::KnapStrike
                | Self::KnapThird
                | Self::KnapDone
        )
    }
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
/// The first of the two hotbar slots the loose-stone shots stock; a picked-up rock lands here.
const LOOSE: usize = 4;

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
        name: "fp-stones",
        lens: Lens::First,
        act: Act::Stones,
    },
    Shot {
        name: "fp-pickup-rock",
        lens: Lens::First,
        act: Act::PickUp,
    },
    Shot {
        name: "fp-flint-both",
        lens: Lens::First,
        act: Act::Flint,
    },
    Shot {
        name: "inventory-offhand",
        lens: Lens::First,
        act: Act::OpenInventory,
    },
    Shot {
        name: "fp-knap-hint",
        lens: Lens::First,
        act: Act::KnapHint,
    },
    Shot {
        name: "fp-knap-picker",
        lens: Lens::First,
        act: Act::KnapPicker,
    },
    Shot {
        name: "fp-knap-half",
        lens: Lens::First,
        act: Act::KnapHalf,
    },
    Shot {
        name: "fp-knap-strike",
        lens: Lens::First,
        act: Act::KnapStrike,
    },
    Shot {
        name: "tp-knap",
        lens: Lens::Orbit(-30.),
        act: Act::KnapThird,
    },
    Shot {
        name: "inventory-knapped",
        lens: Lens::First,
        act: Act::KnapDone,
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

/// The stage: its origin and what the off-hand and stone shots hold.
#[derive(Resource)]
struct Stage {
    /// The floor cell under the player's start.
    at: IVec3,
    /// The torch the off-hand shots hold.
    torch: Item,
    /// Loose stones: their items and how they lie on the ground.
    rock: Item,
    flint: Item,
    rock_block: BlockId,
    flint_block: BlockId,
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
    app.add_plugins(GamePlugin)
        .init_resource::<knapping::ChipFrame>()
        .add_observer(knapping::ChipFrame::observe);
    if !shots.is_empty() && shots.iter().all(|shot| shot.act.knaps()) {
        // The close-up stage and its surrounding landscape fit inside the smallest game view.
        app.world_mut()
            .resource_mut::<voxel_world::StreamingConfig>()
            .radius = 4;
        app.world_mut()
            .resource_mut::<GameSettings>()
            .render_distance = 4;
    }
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
        .insert_resource(voxel_state::DayTime {
            ticks: voxel_state::DayTime::TUNED,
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
        let (
            Some(planks),
            Some(stone),
            Some(water),
            Some(air),
            Some(rock_block),
            Some(flint_block),
        ) = (
            state("planks"),
            state("stone"),
            state("water"),
            state("air"),
            state("rock"),
            state("flint"),
        )
        else {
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
        let (Some(stock), Some(torch), Some(rock), Some(flint)) = (
            stock.into_iter().collect::<Option<Vec<_>>>(),
            item("horizon:torch"),
            item("horizon:rock"),
            item("horizon:flint"),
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
        commands.insert_resource(Self {
            at,
            torch,
            rock,
            flint,
            rock_block,
            flint_block,
        });
        commands.init_resource::<Progress>();
        tracing::info!("built avatar preview stage at {}", at);
    }

    /// Where the stone shots' rock lies: diagonally ahead and left of the standing spot; the
    /// flint lies one cell further left.
    fn rock_cell(&self) -> IVec3 {
        self.at + IVec3::new(-4, 0, 1)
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
            // Standing shots, the stones and every knapping shot.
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
        mut terrain: VoxelWorld<'_, '_>,
        mut knap: KnapDriver<'_, '_>,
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
            // The pick-up shot turns 45 degrees left, toward its rock.
            look.yaw = if matches!(shot.act, Act::Stones | Act::PickUp) {
                std::f32::consts::FRAC_PI_4
            } else {
                0.
            };
            look.pitch = match shot.act {
                Act::Swing(_)
                | Act::Place
                | Act::SwingOffhand(_)
                | Act::PlaceOff => -0.15,
                Act::LookDown(_) => -1.1,
                Act::Stones | Act::PickUp => -0.83,
                // Up at the open sky, where a right click knaps.
                _ if shot.act.knaps() => 0.7,
                _ => -0.05,
            };
            *view = match (shot.lens, shot.act) {
                (Lens::First, _) | (_, Act::KnapThird) => PlayerView::First,
                (Lens::Rear | Lens::Orbit(_), _) => PlayerView::Rear,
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
                Act::Swim
                | Act::PlaceOff
                | Act::Stones
                | Act::PickUp
                | Act::OpenInventory => PICKAXE,
                // Flint in hand and every knapping shot.
                _ => LOOSE,
            };
            // Only the shots that need them hold the off hand and the stone slots.
            for slot in [LOOSE, LOOSE + 1, Inventory::OFFHAND] {
                inventory
                    .slots
                    .take(slot, voxel_player::TransferAmount::Stack);
            }
            let mut give = |slot: usize, item: Item, count: u8| {
                inventory.slots.insert_within(
                    slot..slot + 1,
                    voxel_player::ItemStack::new(item, count),
                );
            };
            if shot.act.torch() {
                give(Inventory::OFFHAND, stage.torch, 16);
            }
            match shot.act {
                act if matches!(act, Act::Flint) || act.knaps() => {
                    give(LOOSE, stage.flint, 8);
                    give(Inventory::OFFHAND, stage.flint, 8);
                },
                Act::OpenInventory => {
                    give(LOOSE, stage.flint, 8);
                    give(LOOSE + 1, stage.rock, 4);
                },
                Act::Stones => {
                    let flint = stage.rock_cell() - IVec3::X;
                    for (cell, block) in [
                        (stage.rock_cell(), stage.rock_block),
                        (flint, stage.flint_block),
                    ] {
                        if let Err(err) = terrain.set_block(cell, block) {
                            tracing::error!(
                                "cannot lay a preview stone: {}",
                                err
                            );
                        }
                    }
                },
                _ => {},
            }
            if let Some(chosen) = HotbarSelection::new(slot) {
                **selection = chosen;
            }
        }
        // Walking starts at once. Strokes are captured at impact: half of the 300 ms
        // `HandSwing` period is 9 frames at 60 Hz.
        let capture = if shot.act.knaps() {
            match knap.drive(
                shot.act,
                frame,
                &mut view,
                &inventory,
                stage.flint,
            ) {
                Ok(capture) => capture,
                Err(error) => {
                    tracing::error!(
                        "avatar preview {} failed at frame {}: {}",
                        shot.name,
                        frame,
                        error
                    );
                    exit.write(AppExit::error());
                    return;
                },
            }
        } else {
            match shot.act {
                Act::Swing(_) | Act::SwingOffhand(_) => LEAD + 9,
                Act::Place | Act::PlaceOff | Act::PickUp => LEAD + 5,
                _ => LEAD,
            }
        };
        let window = knap.pointer.window.0;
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
        if frame + 2 == capture + TAIL && (screen || knap.screen_open()) {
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
            Act::Place | Act::PlaceOff | Act::PickUp if frame == LEAD => {
                mouse.press(MouseButton::Right)
            },
            // The menu toggles on a press the input systems see next frame.
            Act::KnapDone if frame + 6 == capture => {
                key(KeyCode::KeyE, "e", ButtonState::Pressed);
            },
            Act::KnapDone if frame + 5 == capture => {
                key(KeyCode::KeyE, "e", ButtonState::Released);
            },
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
        view: Res<'_, PlayerView>,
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
            // The orbit shot also chips through the first-person camera before posing.
            Lens::Orbit(_)
                if matches!(shot.act, Act::KnapThird)
                    && *view == PlayerView::First =>
            {
                None
            },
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
