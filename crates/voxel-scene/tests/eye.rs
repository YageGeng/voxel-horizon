//! The light around a world camera's eye, which exposure adapts to.

mod common;

use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use voxel_assets::Blocks;
use voxel_block::{BlockId, Face};
use voxel_chunk::ChunkPos;
use voxel_render::CameraEnvironment;
use voxel_world::{ChunkData, ChunkMap, VoxelWorld};

/// A cell high above the test terrain, open to the sky.
const CELL: IVec3 = IVec3::new(7, 121, 7);

/// An app streaming the chunks around [`CELL`], with a world camera at its center.
fn eye_app() -> (App, Entity) {
    let mut app = common::test_app(1);
    // The high preset adapts exposure, which is what reads the eye's light.
    app.insert_resource(voxel_render::ShaderProfile::High.options());
    common::move_anchor(&mut app, CELL.as_vec3());
    assert!(common::run_until(&mut app, 3000, |a| {
        let map = a.world().resource::<ChunkMap>();
        map.0
            .get(&ChunkPos::from_world(CELL).0)
            .is_some_and(|&id| a.world().get::<ChunkData>(id).is_some())
    }));
    let camera = app
        .world_mut()
        .spawn((
            Camera::default(),
            GlobalTransform::from_translation(
                CELL.as_vec3() + Vec3::splat(0.5),
            ),
            CameraEnvironment::default(),
        ))
        .id();
    (app, camera)
}

/// Updates until the camera's eye light equals `expected`.
fn wait_eye_light(app: &mut App, camera: Entity, expected: Vec2) -> bool {
    common::run_until(app, 3000, |a| {
        a.world()
            .get::<CameraEnvironment>(camera)
            .is_some_and(|env| env.eye_light.abs_diff_eq(expected, 1e-6))
    })
}

/// Open sky reads full daylight; a sealed stone cell beside a lamp reads no sky and the
/// lamp's level 14.
#[test]
fn eye_light_reads_the_cell_around_the_eye() {
    let (mut app, camera) = eye_app();
    app.world_mut()
        .get_mut::<CameraEnvironment>(camera)
        .unwrap()
        .eye_light = Vec2::new(0.25, 0.5);
    assert!(
        wait_eye_light(&mut app, camera, Vec2::new(1., 0.)),
        "open sky"
    );
    let r = &app.world().resource::<Blocks>().0;
    let stone = r.default_state(r.block_by_name("stone").unwrap());
    let lamp = r.default_state(r.block_by_name("lamp").unwrap());
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            for side in Face::ALL {
                w.set_block(CELL + side.normal(), stone).unwrap();
            }
            w.set_block(CELL + IVec3::X, lamp).unwrap();
            w.set_block(CELL, BlockId::AIR).unwrap();
        })
        .unwrap();
    assert!(
        wait_eye_light(&mut app, camera, Vec2::new(0., 14. / 15.)),
        "sealed cell beside a lamp: {:?}",
        app.world()
            .get::<CameraEnvironment>(camera)
            .unwrap()
            .eye_light
    );
}

/// Until a chunk's light field arrives, the eye keeps the light it last read, so exposure
/// never jumps on entering the world or crossing into a fresh chunk.
#[test]
fn eye_light_stays_daylit_until_the_light_field_arrives() {
    let (mut app, camera) = eye_app();
    app.update();
    assert_eq!(
        app.world()
            .get::<CameraEnvironment>(camera)
            .unwrap()
            .eye_light,
        Vec2::new(1., 0.),
        "the first frame has no light field yet and keeps open daylight"
    );
    // Move into a neighboring chunk whose field nobody has requested yet.
    let marker = Vec2::new(0.25, 0.5);
    let world = app.world_mut();
    let mut entity = world.entity_mut(camera);
    entity.get_mut::<CameraEnvironment>().unwrap().eye_light = marker;
    *entity.get_mut::<GlobalTransform>().unwrap() =
        GlobalTransform::from_translation(Vec3::new(-24.5, 121.5, 7.5));
    app.update();
    assert_eq!(
        app.world()
            .get::<CameraEnvironment>(camera)
            .unwrap()
            .eye_light,
        marker
    );
}

/// With eye adaptation off, as on the low preset, nothing reads the eye's light, so the eye
/// leases no light field and leaves its reading alone.
#[test]
fn eye_light_is_left_alone_without_eye_adaptation() {
    let (mut app, camera) = eye_app();
    app.insert_resource(voxel_render::ShaderProfile::Low.options());
    let marker = Vec2::new(0.25, 0.5);
    app.world_mut()
        .get_mut::<CameraEnvironment>(camera)
        .unwrap()
        .eye_light = marker;
    // Long enough for the open-sky reading the other tests wait for to arrive.
    let read = common::run_until(&mut app, 1000, |a| {
        a.world()
            .get::<CameraEnvironment>(camera)
            .unwrap()
            .eye_light
            != marker
    });
    assert!(!read, "the eye read its light without eye adaptation");
}

/// Fills a stone-walled shaft above `CELL` with water sources up through `top` and air above,
/// rewriting the whole shaft so earlier water cannot flow back down.
fn pour_column(app: &mut App, top: i32) {
    const SHAFT_TOP: i32 = CELL.y + 6;
    let r = &app.world().resource::<Blocks>().0;
    let stone = r.default_state(r.block_by_name("stone").expect("stone block"));
    let water = r.default_state(r.block_by_name("water").expect("water block"));
    app.world_mut()
        .run_system_once(move |mut w: VoxelWorld<'_, '_>| {
            for y in CELL.y - 1..=SHAFT_TOP {
                for side in [IVec3::X, -IVec3::X, IVec3::Z, -IVec3::Z] {
                    w.set_block(IVec3::new(CELL.x, y, CELL.z) + side, stone)
                        .expect("shaft wall");
                }
            }
            w.set_block(CELL - IVec3::Y, stone).expect("shaft floor");
            for y in CELL.y..=SHAFT_TOP {
                let cell = IVec3::new(CELL.x, y, CELL.z);
                let block = if y <= top { water } else { BlockId::AIR };
                w.set_block(cell, block).expect("shaft cell");
            }
        })
        .expect("pour the column");
}

/// Moves the camera's eye to height `y` in the column and updates until `done` holds.
fn eye_at(
    app: &mut App,
    camera: Entity,
    y: f32,
    done: impl Fn(&CameraEnvironment) -> bool,
) -> bool {
    *app.world_mut()
        .get_mut::<GlobalTransform>(camera)
        .expect("camera transform") =
        GlobalTransform::from_translation(Vec3::new(7.5, y, 7.5));
    common::run_until(app, 3000, |a| {
        a.world()
            .get::<CameraEnvironment>(camera)
            .is_some_and(&done)
    })
}

/// An eye under water finds the surface of its column, a source's 8/9 of a cell above the
/// topmost water cell, and finds it again after the column changes and the eye re-enters.
#[test]
fn water_surface_is_found_only_underwater() {
    let (mut app, camera) = eye_app();
    let top = CELL.y + 3;
    pour_column(&mut app, top);
    let surface = |top: i32| top as f32 + 8. / 9.;
    let first = surface(top);
    assert!(
        eye_at(&mut app, camera, CELL.y as f32 + 0.5, |env| {
            env.underwater && (env.water_surface - first).abs() < 1e-3
        }),
        "deep in the column"
    );
    assert!(
        eye_at(&mut app, camera, CELL.y as f32 + 2.5, |env| {
            env.underwater && (env.water_surface - first).abs() < 1e-3
        }),
        "higher in the column"
    );
    assert!(
        eye_at(&mut app, camera, top as f32 + 3.5, |env| !env.underwater),
        "out of the water"
    );
    pour_column(&mut app, CELL.y + 1);
    let lower = surface(CELL.y + 1);
    assert!(
        eye_at(&mut app, camera, CELL.y as f32 + 0.5, |env| {
            env.underwater && (env.water_surface - lower).abs() < 1e-3
        }),
        "re-entering a shorter column: {:?}",
        app.world()
            .get::<CameraEnvironment>(camera)
            .unwrap()
            .water_surface
    );
}
