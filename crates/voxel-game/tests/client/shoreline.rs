//! Exercise the capture setup without starting the window or GPU loop.
#[path = "../../examples/shoreline/coast.rs"]
mod coast;

use std::{collections::BTreeMap, path::Path, sync::Arc};

use bevy::{ecs::system::RunSystemOnce, prelude::*};
use coast::Coast;
use voxel_assets::ContentRules;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};
use voxel_core::WorldSeed;
use voxel_world::{
    ChunkData, ChunkMap, Generator, StreamingAnchor, StreamingStats,
};

/// Sea level of the shipped pack, the top water cell of the reference transect.
const SEA: i32 = 128;

/// The actual capture camera must frame the wet bed and the dry beach together.
#[test]
fn capture_camera_frames_both_sides_of_the_shore() {
    let mut world = World::new();
    world.spawn(Coast::camera(Handle::default()));
    let mut camera =
        world.query_filtered::<&Transform, With<StreamingAnchor>>();
    let view = camera.single(&world).unwrap().compute_affine().inverse();
    let half_height = (PerspectiveProjection::default().fov * 0.5).tan();
    for (x, bed, _) in Coast::TRANSECT {
        let sample = IVec3::new(x, bed, Coast::ROW).as_vec3() + 0.5;
        let p = view.transform_point3(sample);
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
    let &(_, bed, ground) = Coast::TRANSECT
        .iter()
        .find(|&&(x, _, _)| p.x == x && p.z == Coast::ROW)?;
    Some(if p.y <= bed {
        ground
    } else if p.y > SEA {
        "air"
    } else {
        "water"
    })
}

/// Every cell the validation reads: each bed, its water column and the air above.
fn transect_cells() -> impl Iterator<Item = IVec3> {
    Coast::TRANSECT.into_iter().flat_map(|(x, bed, _)| {
        (bed..=bed.max(SEA) + 1).map(move |y| IVec3::new(x, y, Coast::ROW))
    })
}

/// The presence of water elsewhere cannot qualify an empty, dry or incorrectly layered capture site.
#[test]
fn water_pass_alone_cannot_qualify_the_transect() {
    Coast::check_transect(SEA, reference).unwrap();
    for (cell, replacement) in [
        (IVec3::new(-1569, 129, Coast::ROW), Some("veloren_sand")),
        (IVec3::new(-1545, 127, Coast::ROW), None),
        (IVec3::new(-1551, 128, Coast::ROW), Some("air")),
        (IVec3::new(-1552, 129, Coast::ROW), Some("water")),
    ] {
        let result = Coast::check_transect(SEA, |p| {
            if p == cell { replacement } else { reference(p) }
        });
        assert!(result.is_err(), "accepted incorrect block at {cell}");
    }
}

/// The example must validate real voxel reads across the seams and reject a missing chunk.
#[test]
fn capture_requires_every_installed_chunk() {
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
    // The transect crosses horizontal seams and the vertical seam at sea level.
    let mut owned: BTreeMap<_, Chunk> = BTreeMap::new();
    for at in transect_cells() {
        let (owner, local) = ChunkPos::from_world(at);
        let block = rules
            .blocks
            .0
            .block_by_name(reference(at).unwrap())
            .unwrap();
        owned
            .entry(owner.0.to_array())
            .or_insert(Chunk::Uniform(BlockId::AIR))
            .set(local, rules.blocks.0.default_state(block));
    }
    assert!(owned.len() > 2, "the transect must cross chunk seams");
    let mut world = World::new();
    let mut chunks = ChunkMap::default();
    for (pos, chunk) in owned {
        let entity = world.spawn(ChunkData(Arc::new(chunk))).id();
        chunks.0.insert(ChunkPos(IVec3::from_array(pos)), entity);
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
    let deep = ChunkPos::from_world(IVec3::new(-1533, 124, Coast::ROW)).0;
    world.resource_mut::<ChunkMap>().0.remove(&deep);
    let result = world
        .run_system_once(|coast: Coast<'_, '_>| coast.validate())
        .unwrap();
    assert!(result.unwrap_err().contains("found None"));
}
