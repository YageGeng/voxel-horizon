//! Lays every decorative sprite of the wild flora and decor families out on a floating stone
//! floor and photographs them one row at a time, so their models can be reviewed together.
//!
//! `cargo run --release -p voxel-game --example gallery -- <out-dir> [flora|decor|all] [Name,...]`
//!
//! Each screenshot is `<family>-<row>.png`; `index.txt` lists the sprites of every row from
//! left to right. Ceiling sprites hang under a stone block.
#[path = "../common/photo.rs"]
mod photo;

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
};

use bevy::prelude::*;
use photo::Photographer;
use typed_builder::TypedBuilder;
use voxel_avatar::HidePlayerAvatar;
use voxel_block::{BlockId, BlockRegistry, Face};
use voxel_core::{DayTime, GameState, WorldSeed};
use voxel_game::GamePlugin;
use voxel_player::{PlayerSet, SpectatorCamera};
use voxel_render::ShaderProfile;
use voxel_scene::{HorizonCoverage, StreamingQueues};
use voxel_world::{
    EditError, ReadVoxels, StreamingAnchor, StreamingConfig, StreamingStats,
    VoxelWorld,
};

/// One row of sprites, the edits that build it and the camera that frames it.
#[derive(TypedBuilder)]
struct Row {
    /// Screenshot file stem.
    name: String,
    /// Sprites from left to right as the camera sees them.
    sprites: Vec<String>,
    /// The floor cell under the row's first sprite.
    start: IVec3,
    /// The floor, the sprites and the ceilings above hanging sprites.
    edits: Vec<(IVec3, BlockId)>,
    /// Edits already applied; the rest wait for their chunks to load.
    #[builder(default)]
    applied: usize,
}

impl Row {
    /// Applies the remaining edits until a chunk is still loading; returns whether all are
    /// done. Edits that can never succeed are reported once and skipped.
    fn place(&mut self, world: &mut VoxelWorld<'_, '_>) -> bool {
        while let Some(&(cell, id)) = self.edits.get(self.applied) {
            match world.set_block(cell, id) {
                Ok(_) => {},
                Err(EditError::NotLoaded(_)) => return false,
                Err(error) => tracing::warn!(
                    "skipped gallery edit at {} in {}: {}",
                    cell,
                    self.name,
                    error
                ),
            }
            self.applied += 1;
        }
        true
    }

    /// The camera transform facing the row from +z, so it reads left to right and the rows
    /// photographed earlier lie behind the camera.
    fn view(&self) -> Transform {
        let width = (self.sprites.len() - 1) as f32 * Gallery::SPACING as f32;
        let center = Vec3::new(width / 2. + 0.5, 0., 0.5);
        let target = self.start.as_vec3() + center + Gallery::FOCUS;
        Transform::from_translation(target + Gallery::EYE)
            .looking_at(target, Vec3::Y)
    }
}

/// The families and sprites to show, and the rows still to place and photograph.
#[derive(Resource, TypedBuilder)]
struct Gallery {
    /// Block families, by block name.
    families: Vec<&'static str>,
    /// Only these sprites, when given.
    #[builder(default)]
    only: Option<Vec<String>>,
    /// Rows still to photograph, laid out from the registry once the content has loaded.
    #[builder(default)]
    rows: Option<VecDeque<Row>>,
    /// Whether the front row is fully placed.
    #[builder(default)]
    placed: bool,
}

impl Gallery {
    /// Floor height, in open air above the highest mountains along the rows.
    const FLOOR: i32 = 600;
    /// Sprites per row.
    const PER_ROW: usize = 5;
    /// Blocks between neighboring sprites of a row.
    const SPACING: i32 = 2;
    /// Blocks between rows; each new row is laid further toward -z.
    const ROW_GAP: i32 = 16;
    /// Point the camera aims at, above the floor cell at the row's center.
    const FOCUS: Vec3 = Vec3::new(0., 1.5, 0.);
    /// Camera position relative to that point: above and in front of the row.
    const EYE: Vec3 = Vec3::new(0., 1.9, 6.6);
    /// Reference seed of every gallery run.
    const SEED: i32 = 20_261_128;
    /// Streaming radius in chunks; one row fits well within it.
    const RADIUS: i32 = 4;

    /// Lays out every requested sprite of the families in rows, with the edits that build them.
    ///
    /// # Errors
    /// A family is not in the content pack, or a requested sprite is in none of them.
    fn layout(
        &self,
        registry: &BlockRegistry,
    ) -> Result<VecDeque<Row>, String> {
        let stone = registry
            .block_by_name("stone")
            .map(|b| registry.default_state(b))
            .ok_or("the content pack has no stone")?;
        let mut sprites = Vec::new();
        for family in &self.families {
            let block = registry
                .block_by_name(family)
                .map(|b| registry.block(b))
                .ok_or_else(|| format!("unknown sprite family {family}"))?;
            let short = family.trim_start_matches("veloren_");
            for offset in 0..block.state_count {
                let id = BlockId(block.first_state.0 + offset);
                let Some(sprite) = registry.property(id, "source_sprite")
                else {
                    continue;
                };
                if self
                    .only
                    .as_ref()
                    .is_none_or(|only| only.iter().any(|s| s == sprite))
                {
                    sprites.push((short, sprite.to_owned(), id));
                }
            }
        }
        if let Some(only) = &self.only {
            let missing: Vec<_> = only
                .iter()
                .filter(|s| !sprites.iter().any(|(_, sprite, _)| sprite == *s))
                .collect();
            if !missing.is_empty() {
                return Err(format!("no such sprites: {missing:?}"));
            }
        }
        let mut rows = VecDeque::new();
        let mut numbers = HashMap::<&str, usize>::new();
        for family in sprites.chunk_by(|a, b| a.0 == b.0) {
            for group in family.chunks(Self::PER_ROW) {
                let Some(&(short, ..)) = group.first() else {
                    continue;
                };
                let number = numbers.entry(short).or_default();
                let z = -(rows.len() as i32) * Self::ROW_GAP;
                let start = IVec3::new(0, Self::FLOOR, z);
                let ids = group.iter().map(|(_, _, id)| *id);
                rows.push_back(
                    Row::builder()
                        .name(format!("{short}-{number:02}"))
                        .sprites(
                            group.iter().map(|(_, s, _)| s.clone()).collect(),
                        )
                        .start(start)
                        .edits(Self::edits(registry, start, stone, ids))
                        .build(),
                );
                *number += 1;
            }
        }
        Ok(rows)
    }

    /// The floor under a row starting at `start`, its sprites `ids` and a stone block above
    /// every sprite that hangs from a ceiling.
    fn edits(
        registry: &BlockRegistry,
        start: IVec3,
        stone: BlockId,
        ids: impl Iterator<Item = BlockId>,
    ) -> Vec<(IVec3, BlockId)> {
        let mut edits = Vec::new();
        for x in -2..(Self::PER_ROW as i32 * Self::SPACING + 1) {
            for z in -2..=2 {
                edits.push((start + IVec3::new(x, 0, z), stone));
            }
        }
        for (i, id) in ids.enumerate() {
            let cell = start + IVec3::new(i as i32 * Self::SPACING, 1, 0);
            if matches!(registry.support(id), Some((Face::Up, _))) {
                edits.push((cell + IVec3::Y, stone));
            }
            edits.push((cell, id));
        }
        edits
    }

    /// Writes `index.txt`, the sprites of every row from left to right.
    fn write_index(
        rows: &VecDeque<Row>,
        photographer: &Photographer,
    ) -> std::io::Result<()> {
        let lines: Vec<_> = rows
            .iter()
            .map(|row| format!("{}: {}\n", row.name, row.sprites.join(" ")))
            .collect();
        std::fs::write(photographer.path("index.txt"), lines.concat())
    }

    /// Lays out the rows once the content and the spawn area have loaded, and writes the index.
    fn lay_out(
        mut gallery: ResMut<'_, Self>,
        photographer: Res<'_, Photographer>,
        world: Option<VoxelWorld<'_, '_>>,
        stats: Option<Res<'_, StreamingStats>>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let (Some(world), true, true) = (
            world,
            stats.is_some_and(|s| s.initial_done),
            gallery.rows.is_none(),
        ) else {
            return;
        };
        let laid = gallery.layout(world.registry()).and_then(|rows| {
            Self::write_index(&rows, &photographer)
                .map_err(|e| e.to_string())?;
            Ok(rows)
        });
        match laid {
            Ok(rows) => {
                tracing::info!("gallery laid out in {} rows", rows.len());
                gallery.rows = Some(rows);
            },
            Err(error) => {
                tracing::error!("cannot lay out the gallery: {}", error);
                exit.write(AppExit::error());
            },
        }
    }

    /// Switches to the spectator, aims it at the front row and places that row as its
    /// chunks load.
    fn aim(
        mut gallery: ResMut<'_, Self>,
        mut world: Option<VoxelWorld<'_, '_>>,
        mut keys: ResMut<'_, ButtonInput<KeyCode>>,
        mut camera: Query<
            '_,
            '_,
            (&mut Transform, Has<StreamingAnchor>),
            With<SpectatorCamera>,
        >,
    ) {
        let (Some(world), Ok((mut transform, active))) =
            (world.as_mut(), camera.single_mut())
        else {
            return;
        };
        if !Photographer::spectate(&mut keys, active) || gallery.placed {
            return;
        }
        let Some(row) = gallery.rows.as_mut().and_then(VecDeque::front_mut)
        else {
            return;
        };
        // The camera is written only while its row is being built.
        *transform = row.view();
        gallery.placed = row.place(world);
    }

    /// Photographs the front row once it is placed and settled, then moves to the next.
    fn capture(
        mut gallery: ResMut<'_, Self>,
        mut photographer: ResMut<'_, Photographer>,
        mut commands: Commands<'_, '_>,
        queues: StreamingQueues<'_, '_>,
        horizon: Res<'_, HorizonCoverage>,
        mut exit: MessageWriter<'_, AppExit>,
    ) {
        let placed = gallery.placed;
        let Some(rows) = gallery.rows.as_mut() else {
            return;
        };
        let Some(row) = rows.front() else {
            photographer.finish(&mut exit);
            return;
        };
        if !placed {
            photographer.hold();
            return;
        }
        if !photographer.settled(&queues, &horizon) {
            return;
        }
        photographer.shoot(&mut commands, &row.name);
        rows.pop_front();
        gallery.placed = false;
    }
}

/// Parses `<out-dir> [flora|decor|all] [Name,...]` and runs the game.
fn main() -> AppExit {
    let mut args = std::env::args().skip(1);
    let output =
        PathBuf::from(args.next().unwrap_or_else(|| "target/gallery".into()));
    let families = match args.next().as_deref() {
        Some("flora") => vec!["veloren_flora"],
        Some("decor") => vec!["veloren_decor"],
        None | Some("all") => vec!["veloren_flora", "veloren_decor"],
        Some(other) => {
            eprintln!("unknown family {other}; expected flora, decor or all");
            return AppExit::error();
        },
    };
    let only = args
        .next()
        .map(|list| list.split(',').map(str::to_owned).collect());
    if let Err(error) = std::fs::create_dir_all(&output) {
        eprintln!("cannot create {}: {error}", output.display());
        return AppExit::error();
    }
    App::new()
        .add_plugins(GamePlugin)
        .insert_resource(ShaderProfile::High.options())
        .insert_resource(
            StreamingConfig::builder()
                .radius(Gallery::RADIUS)
                .max_in_flight(128)
                .mesh_swaps_per_frame(96)
                .build(),
        )
        .insert_resource(WorldSeed(Gallery::SEED))
        .insert_resource(DayTime {
            ticks: DayTime::TUNED,
            advance: false,
        })
        .insert_resource(HidePlayerAvatar)
        .insert_resource(Photographer::new(output))
        .insert_resource(
            Gallery::builder().families(families).only(only).build(),
        )
        .add_systems(Startup, Photographer::setup)
        .add_systems(
            Update,
            (Gallery::lay_out, Gallery::aim)
                .chain()
                .before(PlayerSet::Input)
                .run_if(in_state(GameState::InGame)),
        )
        .add_systems(
            PostUpdate,
            (Photographer::hide_ui, Gallery::capture)
                .run_if(in_state(GameState::InGame)),
        )
        .run()
}
