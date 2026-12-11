//! Cross-chunk regressions through the production particle, lighting and GPU upload schedules.
use std::sync::Arc;

use bevy::prelude::*;
use voxel_block::{BlockId, Face};
use voxel_chunk::{Chunk, ChunkPos};
use voxel_particles::MiningDebris;
use voxel_world::{
    ChunkCoord, ChunkData, ChunkEntity, ChunkMap, StreamingConfig,
};

use super::{FRAME, Scene};

/// At x=32 the next chunk's light is delayed. Flying chips retain their current sample, then respond to its lamp.
#[test]
#[ignore = "requires a graphics adapter with compute and render readback"]
fn crossing_a_chunk_boundary_waits_for_its_light_field() {
    let mut scene = Scene::new(true);
    let stone = scene.state("stone");
    // Preload the eastern column's meshing neighbours. Radius zero initially prevents that column
    // from publishing a field, while its blocks are already available for collision.
    let air = Arc::new(Chunk::Uniform(BlockId::AIR));
    let world = scene.app.world_mut();
    for z in -1..=1 {
        for y in ChunkPos::MIN_Y..ChunkPos::MAX_Y {
            let pos = ChunkPos(IVec3::new(2, y, z));
            let id = world
                .spawn((
                    ChunkEntity,
                    ChunkCoord(pos),
                    ChunkData(Arc::clone(&air)),
                    Transform::from_translation(pos.origin().as_vec3()),
                ))
                .id();
            world.resource_mut::<ChunkMap>().0.insert(pos, id);
        }
    }
    world.resource_mut::<StreamingConfig>().max_in_flight = 4;
    // Extend the existing low roof into the next chunk so the lamp has a measurable effect.
    for x in 32..=36 {
        for z in 12..=20 {
            scene.set(IVec3::new(x, 20, z), stone);
        }
    }
    scene.look(Vec2::new(32., 16.65), 1.25);
    scene.emit(MiningDebris::Hit {
        state: stone,
        point: Vec3::new(31.91, 16.72, 16.5),
        face: Face::East,
    });
    let before =
        scene.wait_image("light before x=32", |image| !image.pixels.is_empty());
    assert!(before.pixels.iter().all(|(p, _)| p.x < 32.));
    scene.frames(12, FRAME);
    let pending = scene.capture();
    assert!(
        !pending.pixels.is_empty()
            && pending.pixels.iter().all(|(p, _)| p.x > 32.),
        "crossing into the pending neighbour lost its previous light sample"
    );
    scene.set(IVec3::new(33, 16, 16), scene.state("lamp"));
    scene
        .app
        .world_mut()
        .resource_mut::<StreamingConfig>()
        .radius = 1;
    scene.wait_image("relit neighbouring chunk", |image| {
        !image.pixels.is_empty()
            && image.mean_light() > pending.mean_light() + 0.04
    });
}
