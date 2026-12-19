//! Build a stone watchtower, cross the real mesh boundary and return to demolish it.
//! cargo run --release -p voxel-game --example landmarks -- target/horizon/tower
#[path = "../common/photo.rs"]
mod photo;

use bevy::{ecs::system::SystemParam, prelude::*};
use photo::{PhotoScene, Photographer};
use std::path::PathBuf;
use typed_builder::TypedBuilder;
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::ChunkPos;
use voxel_core::{DayTime, WeatherKind};
use voxel_player::SpectatorCamera;
use voxel_scene::WeatherPreset;
use voxel_world::{
    ChunkMap, Generator, LandmarkJobs, Landmarks, ReadVoxels, StreamingAnchor,
    StreamingConfig, VoxelWorld,
};

// The tower site's footprint and sight lines were surveyed on terrain revision 14.
const _: () = assert!(
    voxel_world::TERRAIN_REVISION == 14,
    "re-survey the watchtower site for the new terrain"
);

/// All edits use the gameplay path, including removing the lanterns on the return flight.
struct Tower {
    base: IVec3,
    blocks: Vec<(IVec3, BlockId)>,
    original: Vec<(IVec3, BlockId)>,
}

impl Tower {
    /// One column straddling several vertical slices, with open arches and a stepped roof.
    fn plan(generator: &Generator, registry: &BlockRegistry) -> Self {
        // A flat ridge with clear sight lines to every shot. Keep x and z at 16 mod 32
        // so the shot offsets keep their chunk positions.
        let (x, z) = (-1360, 336);
        let base = IVec3::new(x, generator.surface_at(x, z).ground + 1, z);
        let block = |name| {
            registry.default_state(
                registry.block_by_name(name).expect("watchtower block"),
            )
        };
        let (stone, dark, red, trim, lamp) = (
            block("stone"),
            block("brown_terracotta"),
            block("red_terracotta"),
            block("white_terracotta"),
            block("lamp"),
        );
        let mut blocks = Vec::new();
        for dx in -9i32..=9 {
            for dz in -9i32..=9 {
                let distance = dx.abs().max(dz.abs());
                let along = dx.abs().min(dz.abs());
                let floor =
                    generator.surface_at(x + dx, z + dz).ground + 1 - base.y;
                for dy in floor..=65 {
                    let material = match dy {
                        ..=3 if distance == 8 => dark,
                        4..=6 | 38..=40 if (6..=8).contains(&distance) => trim,
                        7..=37 if distance == 6 => match (along, dy % 10) {
                            (2, 2..=4) => lamp,
                            (0..=4, 8..=9) | (6, _) => dark,
                            _ => stone,
                        },
                        41..=48 if distance == 7 && along >= 6 => dark,
                        41..=48 if distance == 6 && along == 0 => trim,
                        43..=46
                            if distance == 5 && (2..=3).contains(&along) =>
                        {
                            lamp
                        },
                        49..=50 if (5..=9).contains(&distance) => dark,
                        51..=63 if distance == 9 - (dy - 50) * 2 / 3 => red,
                        64 if distance <= 1 => dark,
                        65 if distance == 0 => lamp,
                        _ => continue,
                    };
                    blocks.push((base + IVec3::new(dx, dy, dz), material));
                }
            }
        }
        tracing::info!(
            "planned {} watchtower blocks at {}",
            blocks.len(),
            base
        );
        Self {
            base,
            blocks,
            original: Vec::new(),
        }
    }

    /// Replace lamps with stone while the entire building is still resident.
    /// The undo stack keeps the cells that predate both construction and relighting.
    fn extinguish(&self, world: &mut VoxelWorld<'_, '_>) -> Result {
        let registry = world.registry();
        let stone = registry.default_state(
            registry.block_by_name("stone").ok_or("missing stone")?,
        );
        for &(cell, _) in &self.original {
            let id = world
                .block(cell)
                .ok_or("tower unloaded before lamp replacement")?;
            if world.registry().emissions().level(id) != 0 {
                world.set_block(cell, stone)?;
            }
        }
        Ok(())
    }

    /// Stage a limited number of writes each frame to exercise invalidation during construction.
    fn edit(
        &mut self,
        world: &mut VoxelWorld<'_, '_>,
        remove: bool,
    ) -> Result<bool> {
        let pending = if remove {
            &mut self.original
        } else {
            &mut self.blocks
        };
        let mut undo = Vec::new();
        for _ in 0..160 {
            let Some(&(cell, id)) = pending.last() else {
                break;
            };
            if world.block(cell).is_none() {
                break;
            }
            let previous = world.set_block(cell, id)?;
            if !remove {
                undo.push((cell, previous));
            }
            pending.pop();
        }
        let done = pending.is_empty();
        self.original.extend(undo);
        Ok(done)
    }
}

/// Fixed camera shots bracket the complete chunk handoff and revisit the same distant view.
#[derive(Resource, Default)]
struct Tour {
    tower: Option<Tower>,
    step: usize,
    ready: bool,
}

#[derive(SystemParam, TypedBuilder)]
struct CameraRig<'w, 's> {
    keys: ResMut<'w, ButtonInput<KeyCode>>,
    day: ResMut<'w, DayTime>,
    weather: ResMut<'w, WeatherPreset>,
    camera: Query<
        'w,
        's,
        (&'static mut Transform, Has<StreamingAnchor>),
        With<SpectatorCamera>,
    >,
}

/// Check camera settling and authoritative residency against the same frame.
#[derive(SystemParam, TypedBuilder)]
struct TowerScene<'w, 's> {
    photo: PhotoScene<'w, 's>,
    map: Res<'w, ChunkMap>,
    landmarks: Res<'w, Landmarks>,
    surveys: Res<'w, LandmarkJobs>,
}

impl Tour {
    /// Eye offset from the tower base for the distant views.
    const FAR: Vec3 = Vec3::new(380., 83., 306.);
    const LIGHTS_OFF: usize = 7;
    /// Eye offsets from the tower base, which follows the generated ground, so only
    /// the relief between the site and each eye can block a view.
    const SHOTS: [(&str, Vec3, u64); 10] = [
        ("01-near", Vec3::new(88., 45., 69.), 21_900),
        // This frame includes the complementary near and distant masks.
        ("01b-blend", Vec3::new(112., 47., 86.), 21_900),
        // With a radius of six, these poses move from offset (5,3) to (5,4).
        ("02-inside", Vec3::new(148., 49., 111.), 21_900),
        ("03-outside", Vec3::new(148., 49., 113.), 21_900),
        ("04-day", Self::FAR, 21_900),
        ("05-night", Self::FAR, 47_100),
        ("06-return", Vec3::new(88., 45., 69.), 47_100),
        ("06b-unlit", Self::FAR, 47_100),
        ("06c-unlit-return", Vec3::new(88., 45., 69.), 47_100),
        ("07-removed", Self::FAR, 47_100),
    ];

    /// Revisit the tower before removal so demolition never edits an unsubscribed column.
    fn prepare(
        mut tour: ResMut<'_, Self>,
        mut rig: CameraRig<'_, '_>,
        generator: Res<'_, Generator>,
        mut world: VoxelWorld<'_, '_>,
    ) -> Result {
        let Some(&(_, offset, ticks)) = Self::SHOTS.get(tour.step) else {
            return Ok(());
        };
        let Ok((mut transform, active)) = rig.camera.single_mut() else {
            return Ok(());
        };
        if !Photographer::spectate(&mut rig.keys, active) {
            return Ok(());
        }
        rig.day.ticks = ticks;
        rig.weather
            .set_if_neq(WeatherPreset(Some(WeatherKind::Clear)));
        let step = tour.step;
        let already_placed = tour.ready;
        let tower = tour
            .tower
            .get_or_insert_with(|| Tower::plan(&generator, world.registry()));
        let target = tower.base.as_vec3() + Vec3::new(0.5, 32., 0.5);
        let complete = match step {
            0 => tower.edit(&mut world, false)?,
            Self::LIGHTS_OFF if !already_placed => {
                tower.extinguish(&mut world)?;
                true
            },
            step if step + 1 == Self::SHOTS.len() => {
                tower.edit(&mut world, true)?
            },
            _ => true,
        };
        let eye = tower.base.as_vec3()
            + if complete { offset } else { Self::SHOTS[0].1 };
        *transform =
            Transform::from_translation(eye).looking_at(target, Vec3::Y);
        tour.ready = complete;
        Ok(())
    }

    /// Refuse to photograph a supposed distant landmark still backed by local voxel chunks.
    fn capture(
        mut tour: ResMut<'_, Self>,
        mut photographer: ResMut<'_, Photographer>,
        scene: TowerScene<'_, '_>,
        mut commands: Commands<'_, '_>,
        mut exit: MessageWriter<'_, AppExit>,
    ) -> Result {
        let Some(&(name, offset, _)) = Self::SHOTS.get(tour.step) else {
            photographer.finish(&mut exit);
            return Ok(());
        };
        // Demolition becomes observable only after the final empty survey completes.
        if !tour.ready
            || !scene.surveys.is_idle()
            || !photographer.settled(&scene.photo)
        {
            return Ok(());
        }
        let column = ChunkPos::from_world(
            tour.tower.as_ref().expect("built tower").base,
        )
        .0
        .0
        .xz();
        let mut lamps = 0;
        let mut blocks = 0;
        let mut bytes = 0;
        for (&pos, chunk) in scene.landmarks.chunks() {
            let cells = &chunk.cells;
            if pos.0.xz() != column {
                continue;
            }
            for cell in cells.iter() {
                lamps += cell.lights.bits.count_ones();
                blocks += cell.solids.bits.count_ones();
            }
            // Report a real encoded replacement with epoch one, excluding transport headers.
            bytes += voxel_protocol::encode_frame(
                &voxel_protocol::ControlS2C::Landmark {
                    epoch: voxel_protocol::ChunkEpoch(1),
                    pos: pos.0.to_array(),
                    cells: cells.to_vec(),
                },
            )?
            .len();
        }
        let loaded = scene.map.0.column_len(column);
        if offset == Self::FAR && loaded != 0 {
            return Err("tower still in the full chunk map".into());
        }
        let removed = tour.step + 1 == Self::SHOTS.len();
        if (tour.step >= Self::LIGHTS_OFF) != (lamps == 0)
            || removed != (blocks == 0)
        {
            return Err("tower did not match the committed landmark set".into());
        }
        tracing::info!(
            "photographing {name}: {loaded} local slices, {blocks} landmark blocks, {lamps} lights, {bytes} encoded bytes"
        );
        photographer.shoot(&mut commands, name);
        tour.ready = false;
        tour.step += 1;
        Ok(())
    }
}

/// Use the same transient world, rendering profile and exposure settling as landscapes.
fn main() -> AppExit {
    let output = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("target/horizon/tower"), PathBuf::from);
    Photographer::run(output, Tour::prepare, Tour::capture, |app| {
        app.init_resource::<Tour>();
        let mut streaming = app.world_mut().resource_mut::<StreamingConfig>();
        streaming.radius = 6;
        streaming.max_in_flight = 348;
    })
}
