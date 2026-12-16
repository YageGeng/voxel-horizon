//! Exercise the capture setup without starting the window or GPU loop.
#[path = "../../examples/shoreline/coast.rs"]
mod coast;

use std::{path::Path, sync::Arc};

use bevy::{ecs::system::RunSystemOnce, prelude::*};
use coast::Coast;
use voxel_assets::ContentRules;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_core::WorldSeed;
use voxel_world::{
    ChunkData, ChunkMap, Generator, StreamingAnchor, StreamingStats,
};

/// The actual capture camera must frame the wet bed and the dry beach together.
#[test]
fn capture_camera_frames_both_sides_of_the_shore() {
    let mut world = World::new();
    world.spawn(Coast::camera(Handle::default()));
    let mut camera =
        world.query_filtered::<&Transform, With<StreamingAnchor>>();
    let view = camera.single(&world).unwrap().compute_affine().inverse();
    let half_height = (PerspectiveProjection::default().fov * 0.5).tan();
    for x in [-1153., -1146., -1134., -1133.] {
        let p = view.transform_point3(Vec3::new(x + 0.5, 48.5, -305.5));
        assert!(
            p.z < 0.
                && p.y.abs() < -p.z * half_height
                && p.x.abs() < -p.z * half_height * 16. / 9.,
            "shore sample at x={x} is outside the capture frustum: {p}"
        );
    }
}

/// The example's reference transect, independent of changes to the terrain generator.
fn reference(p: IVec3) -> Option<&'static str> {
    let (bed, ground) = match (p.x, p.z) {
        (-1153 | -1152, -306) => (43, "gravel"),
        (-1146, -306) => (45, "dirt"),
        (-1134, -306) => (47, "sand"),
        (-1133, -306) => (48, "sand"),
        _ => return None,
    };
    Some(if p.y <= bed {
        ground
    } else if p.y > 48 {
        "air"
    } else {
        "water"
    })
}

/// The presence of water elsewhere cannot qualify an empty, dry or incorrectly layered capture site.
#[test]
fn water_pass_alone_cannot_qualify_the_transect() {
    Coast::check_transect(reference).unwrap();
    for (cell, replacement) in [
        (IVec3::new(-1152, 43, -306), Some("sand")),
        (IVec3::new(-1146, 47, -306), None),
        (IVec3::new(-1134, 48, -306), Some("air")),
        (IVec3::new(-1133, 49, -306), Some("water")),
    ] {
        let result = Coast::check_transect(|p| {
            if p == cell { replacement } else { reference(p) }
        });
        assert!(result.is_err(), "accepted incorrect block at {cell}");
    }
}

/// The example must validate real voxel reads across the seam and reject a missing layer.
#[test]
fn capture_requires_both_installed_chunks() {
    let rules = ContentRules::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
    )
    .unwrap();
    let generator = Generator::from_settings(
        &rules.worldgen,
        &rules.blocks.0,
        Some(WorldSeed(Coast::SEED)),
    )
    .unwrap();
    let mut world = World::new();
    let mut chunks = ChunkMap::default();
    // The wet and dry samples straddle a chunk boundary, at the same vertical level.
    for x in [-1153, -1133] {
        let pos = ChunkPos::from_world(IVec3::new(x, 48, -306)).0;
        let mut chunk = Chunk::Uniform(BlockId::AIR);
        for x in [-1153, -1152, -1146, -1134, -1133] {
            for y in 43..=48 {
                let at = IVec3::new(x, y, -306);
                let (owner, local) = ChunkPos::from_world(at);
                if owner == pos {
                    let block = rules
                        .blocks
                        .0
                        .block_by_name(reference(at).unwrap())
                        .unwrap();
                    chunk.set(local, rules.blocks.0.default_state(block));
                }
            }
        }
        let entity = world.spawn(ChunkData(Arc::new(chunk))).id();
        chunks.0.insert(pos, entity);
    }
    world.insert_resource(chunks);
    world.insert_resource(generator);
    world.insert_resource(rules.blocks);
    world.insert_resource(StreamingStats::builder().initial_done(true).build());
    world
        .run_system_once(|coast: Coast<'_, '_>| {
            assert!(coast.streaming.initial_done);
            coast.validate().expect("complete reference shore");
        })
        .unwrap();
    let dry = ChunkPos::from_world(IVec3::new(-1133, 48, -306)).0;
    world.resource_mut::<ChunkMap>().0.remove(&dry);
    let result = world
        .run_system_once(|coast: Coast<'_, '_>| coast.validate())
        .unwrap();
    assert!(result.unwrap_err().contains("found None"));
}
