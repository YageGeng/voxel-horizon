//! Renders one hand-built chunk for visual checks of textures, AO,
//! cutout shadows, translucency and animation.
//!
//! Set `VOXEL_SCREENSHOT=<path.png>` to save a screenshot and exit.

use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::camera_controller::free_camera::{FreeCamera, FreeCameraPlugin};
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use voxel_assets::{Blocks, VoxelAssetsPlugin};
use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{Chunk, ChunkNeighborhood, LocalPos};
use voxel_core::GameState;
use voxel_mesh::{ChunkMesher, MeshScratch};
use voxel_render::{
    CameraEnvironment, IntoPlantMesh, MeshBuffersExt, RenderSet,
    VoxelMaterials, VoxelRenderPlugin,
};

/// Workspace asset folder, resolved at compile time.
const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets");

/// Runs the example.
fn main() -> AppExit {
    App::new()
        .add_plugins((
            DefaultPlugins.set(AssetPlugin {
                file_path: ASSETS.into(),
                ..default()
            }),
            FreeCameraPlugin,
            VoxelAssetsPlugin,
            VoxelRenderPlugin,
        ))
        .add_systems(
            OnEnter(GameState::InGame),
            spawn_scene.after(RenderSet::Materials),
        )
        .add_systems(
            Update,
            screenshot_and_exit.run_if(in_state(GameState::InGame)),
        )
        .run()
}

/// State of `name` with property overrides.
fn state(r: &BlockRegistry, name: &str, props: &[(&str, &str)]) -> BlockId {
    let block = r.block_by_name(name).unwrap_or_default();
    props.iter().fold(r.default_state(block), |id, (k, v)| {
        r.with_property(id, k, v).unwrap_or(id)
    })
}

/// Builds the showcase chunk, meshes it and spawns it with a camera.
fn spawn_scene(
    mut commands: Commands<'_, '_>,
    blocks: Res<'_, Blocks>,
    materials: Res<'_, VoxelMaterials>,
    mut meshes: ResMut<'_, Assets<Mesh>>,
) {
    let r = &blocks.0;
    let mut chunk = Chunk::Uniform(BlockId::AIR);
    let mut put = |x, y, z, id| {
        if let Some(p) = LocalPos::new(x, y, z) {
            chunk.set(p, id);
        }
    };
    for x in 0..16 {
        for z in 0..16 {
            put(x, 0, z, state(r, "grass", &[]));
        }
    }
    for x in 2..5 {
        for z in 2..5 {
            put(x, 1, z, state(r, "stone", &[]));
        }
    }
    put(3, 2, 3, state(r, "stone", &[]));
    put(7, 1, 3, state(r, "oak_log", &[("axis", "x")]));
    put(8, 1, 3, state(r, "oak_log", &[("axis", "x")]));
    put(10, 1, 3, state(r, "carved_log", &[("facing", "south")]));
    put(12, 1, 3, state(r, "stone_slab", &[]));
    put(13, 1, 3, state(r, "stone_slab", &[("half", "top")]));
    for (x, y, z) in [(3, 2, 8), (4, 2, 8), (3, 3, 8), (3, 2, 9)] {
        put(x, y, z, state(r, "oak_leaves", &[]));
    }
    put(7, 1, 8, state(r, "glass", &[]));
    put(7, 2, 8, state(r, "glass", &[]));
    put(9, 1, 8, state(r, "water", &[]));
    put(10, 1, 8, state(r, "water", &[]));
    put(
        12,
        1,
        8,
        state(r, "veloren_flora", &[("source_sprite", "WhiteFlower")]),
    );
    put(
        13,
        1,
        9,
        state(r, "veloren_flora", &[("source_sprite", "LongGrass")]),
    );

    // The front row shows the same fence line with a closed and an open gate.
    for (start, open) in [(2, "false"), (9, "true")] {
        put(start, 1, 12, state(r, "oak_fence", &[("east", "true")]));
        put(
            start + 1,
            1,
            12,
            state(r, "oak_fence_gate", &[("open", open)]),
        );
        put(start + 2, 1, 12, state(r, "oak_fence", &[("west", "true")]));
    }

    let hood = ChunkNeighborhood::new(Arc::new(chunk));
    let mut scratch = MeshScratch::new();
    let data = ChunkMesher {
        registry: r,
        neighborhood: &hood,
        scratch: &mut scratch,
    }
    .build();
    if let Some(mesh) = data.plants.into_plant_mesh() {
        commands.spawn((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(materials.plants.clone()),
        ));
    }
    for (buffers, material) in [
        (data.solid, materials.solid.clone()),
        (data.cutout, materials.cutout.clone()),
        (data.translucent, materials.translucent.clone()),
    ] {
        if !buffers.is_empty() {
            let mesh = buffers.into_mesh(RenderAssetUsages::RENDER_WORLD);
            commands
                .spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(material)));
        }
    }
    commands.spawn((
        Camera3d::default(),
        FreeCamera::default(),
        CameraEnvironment::bundle(),
        Transform::from_xyz(8.0, 7.0, 19.0)
            .looking_at(Vec3::new(8.0, 1.0, 8.0), Vec3::Y),
    ));
}

/// Saves a screenshot after the scene settles when `VOXEL_SCREENSHOT`
/// is set, then exits.
fn screenshot_and_exit(
    mut commands: Commands<'_, '_>,
    mut frames: Local<'_, u32>,
    mut exit: MessageWriter<'_, AppExit>,
) {
    let Ok(path) = std::env::var("VOXEL_SCREENSHOT") else {
        return;
    };
    *frames += 1;
    if *frames == 120 {
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(path));
    }
    if *frames == 150 {
        exit.write(AppExit::Success);
    }
}
