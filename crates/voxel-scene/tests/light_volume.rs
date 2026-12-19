//! The colored light volume receives the occupancy of every loaded chunk inside its window
//! once, again after each edit, and never for chunks outside it.

mod common;

use std::collections::HashMap;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use voxel_block::BlockId;
use voxel_chunk::ChunkPos;
use voxel_render::{ColoredLightUploads, ColoredLightVolume, LightCodes};
use voxel_world::{ChunkData, ChunkMap, ReadVoxels, VoxelReader, VoxelWorld};

/// Uploads seen so far, per chunk: those holding blocks that stop or emit light, and all of
/// them.
#[derive(Default, Resource)]
struct Seen {
    solid: HashMap<IVec3, usize>,
    all: HashMap<IVec3, usize>,
}

impl Seen {
    /// Counts the chunks this frame uploads.
    fn record(
        uploads: Res<'_, ColoredLightUploads>,
        mut seen: ResMut<'_, Self>,
    ) {
        for (chunk, cells) in &uploads.chunks {
            *seen.all.entry(*chunk).or_default() += 1;
            if cells.iter().any(|code| *code != LightCodes::CLEAR) {
                *seen.solid.entry(*chunk).or_default() += 1;
            }
        }
    }
}

/// A streaming world with a near colored light volume around the anchor at the origin.
fn app() -> App {
    let mut app = common::test_app(3);
    let blocks = std::sync::Arc::clone(
        &app.world().resource::<voxel_assets::Blocks>().0,
    );
    app.insert_resource(ColoredLightVolume::new(
        UVec3::new(128, 64, 128),
        &blocks,
    ))
    .init_resource::<ColoredLightUploads>()
    .init_resource::<Seen>()
    .add_systems(Last, (ColoredLightVolume::drain, Seen::record).chain());
    app
}

/// Whether the chunk at `pos` holds data.
fn loaded(app: &App, pos: IVec3) -> bool {
    app.world()
        .resource::<ChunkMap>()
        .0
        .get(&ChunkPos(pos))
        .is_some_and(|e| app.world().get::<ChunkData>(*e).is_some())
}

/// Chunks inside the window upload once when they load and again when edited; loaded chunks
/// outside it never do.
#[test]
fn chunks_in_range_are_written_once_and_on_edit() {
    let mut app = app();
    let inside = IVec3::new(0, 0, 0);
    let outside = IVec3::new(3, 0, 0);
    let ok = common::run_until(&mut app, 5000, |app| {
        loaded(app, inside) && loaded(app, outside)
    });
    assert!(ok, "chunks never loaded");
    for _ in 0..3 {
        app.update();
    }
    // Underground, the inside chunk holds stone once it loads.
    let seen = |app: &App, chunk| {
        app.world().resource::<Seen>().solid.get(&chunk).copied()
    };
    assert_eq!(seen(&app, inside), Some(1));
    assert_eq!(seen(&app, outside), None);
    let stone = {
        let r = &app.world().resource::<voxel_assets::Blocks>().0;
        r.default_state(r.block_by_name("stone").expect("stone"))
    };
    // Whatever the cell holds, the edit changes it.
    let cell = IVec3::new(5, 5, 5);
    let current = app
        .world_mut()
        .run_system_once(move |r: VoxelReader<'_, '_>| r.block(cell))
        .expect("read runs");
    let block = if current == Some(stone) {
        BlockId::AIR
    } else {
        stone
    };
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            w.set_block(cell, block)
        })
        .expect("edit runs")
        .expect("edit applies");
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(seen(&app, inside), Some(2));
}

/// The volume codes the content's blocks: air and water let light through, stone stops it,
/// and the torch and the lamp emit their colors.
#[test]
fn codes_follow_the_registry() {
    let registry = common::registry();
    let codes = LightCodes::from(&registry);
    let code = |name: &str| {
        let id =
            registry.default_state(registry.block_by_name(name).expect(name));
        codes.codes()[usize::from(id.0)]
    };
    assert_eq!(
        codes.codes()[usize::from(BlockId::AIR.0)],
        LightCodes::CLEAR
    );
    assert_eq!(code("water"), LightCodes::CLEAR);
    assert_eq!(code("glass"), LightCodes::CLEAR);
    assert_eq!(code("stone"), LightCodes::OCCLUDER);
    assert!(code("torch") >= 2 && code("lamp") >= 2);
    let torch = codes.palette()[usize::from(code("torch") - 2)];
    // The torch's authored color squared, at level 14, scaled.
    let color = Vec3::new(1.0, 0.55, 0.25);
    let expected = color * color * (14. / 15.) * LightCodes::SOURCE_SCALE;
    assert!(torch.truncate().abs_diff_eq(expected, 0.5), "torch {torch}");
}

/// The first frame writes every chunk of the window, as clear occupancy where nothing has
/// loaded yet, so the volume never keeps light from where it stood before.
#[test]
fn unloaded_chunks_in_the_window_start_clear() {
    let mut app = app();
    // Lift the anchor two rows so the world's floor does not cut the window.
    common::move_anchor(&mut app, Vec3::new(0., 64., 0.));
    app.update();
    let seen = app.world().resource::<Seen>();
    // The near window: 4 × 2 × 4 chunks around the anchor.
    assert_eq!(seen.all.len(), 4 * 2 * 4);
}
