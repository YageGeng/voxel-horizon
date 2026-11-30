//! Loads content folders headlessly and checks the resulting resources.

use std::time::Duration;

use bevy::asset::AssetPlugin;
use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
use bevy::prelude::*;
use bevy::render::storage::{ShaderBuffer, ShaderBufferData};
use bevy::state::app::StatesPlugin;
use voxel_assets::{
    BlockTextures, Blocks, ContentFailure, GameState, Hotbar,
    VoxelAssetsPlugin, WorldgenSettings,
};

fn app_for(dir: &str) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: format!("{}/{dir}", env!("CARGO_MANIFEST_DIR")),
            ..default()
        },
        ImagePlugin::default(),
        StatesPlugin,
        VoxelAssetsPlugin,
    ));
    // bevy_render registers the PNG loader in windowed apps; headless
    // tests register it themselves.
    // bevy_render owns the storage buffer asset type too.
    app.init_asset::<ShaderBuffer>();
    app.register_asset_loader(
        ImageLoader::new(CompressedImageFormats::empty()),
    );
    app.finish();
    app.cleanup();
    app
}

/// Updates until the app enters `InGame`, exits, or gives up.
fn run_until_settled(app: &mut App) {
    for _ in 0..500 {
        app.update();
        let in_game = *app.world().resource::<State<GameState>>().get()
            == GameState::InGame;
        if in_game || app.should_exit().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn real_content_reaches_in_game() {
    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    assert_eq!(
        *app.world().resource::<State<GameState>>().get(),
        GameState::InGame
    );
    let blocks = app.world().resource::<Blocks>();
    // Eighteen content blocks and the implicit air block.
    assert_eq!(blocks.0.block_count(), 19);
    let slots = &app.world().resource::<Hotbar>().0;
    assert_eq!(blocks.0.block(slots[1]).name.to_string(), "horizon:fence");
    assert_eq!(
        blocks.0.block(slots[5]).name.to_string(),
        "horizon:fence_gate"
    );
    assert_eq!(app.world().resource::<Hotbar>().0.len(), 9);
    // Placement may replace water and tall grass.
    let replaceable = blocks.0.tag(&"horizon:replaceable".parse().unwrap());
    let replaceable = replaceable.expect("replaceable tag");
    for name in ["water", "tall_grass"] {
        let state = blocks
            .0
            .default_state(blocks.0.block_by_name(name).unwrap());
        assert!(blocks.0.has_tag(state, replaceable), "{name}");
    }
    assert_eq!(app.world().resource::<WorldgenSettings>().0.seed, 20261128);
    let textures = app.world().resource::<BlockTextures>().clone();
    let image = app
        .world()
        .resource::<Assets<Image>>()
        .get(&textures.array)
        .unwrap();
    // 15 still textures plus 8 water frames.
    assert_eq!(image.texture_descriptor.size.depth_or_array_layers, 23);
    // One `[frames, frame_ms]` pair of u32 per layer.
    let animations = app
        .world()
        .resource::<Assets<ShaderBuffer>>()
        .get(&textures.animations)
        .unwrap();
    assert!(matches!(
        animations.data,
        ShaderBufferData::Initialized { buffer_size, .. } if buffer_size == 23 * 8
    ));
}

/// The shipped models and behaviors agree on gate direction and keep open gates targetable.
#[test]
fn fence_and_gate_geometry_matches_their_connected_states() {
    use voxel_block::{Aabb, BlockId, Face};

    let mut app = app_for("../../assets");
    run_until_settled(&mut app);
    let registry = &app.world().resource::<Blocks>().0;
    let default_id =
        |name| registry.default_state(registry.block_by_name(name).unwrap());
    let fence = default_id("fence");
    let gate = default_id("fence_gate");
    let stone = default_id("stone");
    let bounds = |lo: [f32; 3], hi: [f32; 3]| Aabb {
        min: Vec3::from_array(lo) / 16.,
        max: Vec3::from_array(hi) / 16.,
    };
    let post = bounds([6., 0., 6.], [10., 24., 10.]);
    assert_eq!(registry.state(fence).collision, [post]);
    // The post has two weighted grain directions. Both must occur across a chunk
    // boundary and a second sample at the same cell must use the identical vertices.
    let grain_corner = |x| {
        let mut corner = None;
        registry.state(fence).for_each_face_group(
            IVec3::new(x, 31, 10),
            |faces| {
                corner = faces
                    .iter()
                    .find(|face| face.normal == Vec3::Y)
                    .map(|face| face.corners[0]);
            },
        );
        corner.expect("standalone post has a top face")
    };
    let mut directions = Vec::new();
    for x in -32..64 {
        let corner = grain_corner(x);
        assert_eq!(grain_corner(x), corner);
        if !directions.contains(&corner) {
            directions.push(corner);
        }
    }
    assert_eq!(directions.len(), 2);
    assert_eq!(
        registry.state(fence).selection,
        [bounds([6., 0., 6.], [10., 16., 10.])]
    );
    for (side, property, axis, low) in [
        (Face::North, "north", 2, true),
        (Face::East, "east", 0, false),
        (Face::South, "south", 2, false),
        (Face::West, "west", 0, true),
    ] {
        let arm = registry.connected_state(fence, |face| {
            Some(if face == side { stone } else { BlockId::AIR })
        });
        assert_eq!(registry.property(arm, property), Some("true"));
        let state = registry.state(arm);
        let edge = if low { 0. } else { 1. };
        // Both visible rails reach the adjacent cell, while movement sees one full-height arm.
        assert_eq!(state.selection.len(), 3);
        for rail in &state.selection[1..] {
            let end = if low { rail.min } else { rail.max };
            assert!((end[axis] - edge).abs() < 1e-6);
        }
        for b in &state.collision {
            assert_eq!(b.min.y, 0.);
            assert_eq!(b.max.y, 1.5);
        }
        for x in 0..16 {
            for z in 0..16 {
                let probe =
                    Vec3::new(x as f32 + 0.5, 23.5, z as f32 + 0.5) / 16.;
                let inside = state.collision.iter().any(|b| {
                    probe.cmpge(b.min).all() && probe.cmplt(b.max).all()
                });
                let central_x = (6..10).contains(&x);
                let central_z = (6..10).contains(&z);
                let extends = match side {
                    Face::North => central_x && z < 6,
                    Face::East => central_z && x >= 10,
                    Face::South => central_x && z >= 10,
                    Face::West => central_z && x < 6,
                    _ => false,
                };
                assert_eq!(
                    inside,
                    (central_x && central_z) || extends,
                    "{side:?} {probe:?}"
                );
            }
        }
    }
    for facing in ["north", "east", "south", "west"] {
        let closed = registry.with_property(gate, "facing", facing).unwrap();
        let open = registry.toggled(closed).unwrap();
        let along_x = matches!(facing, "north" | "south");
        let barrier = if along_x {
            bounds([0., 0., 6.], [16., 24., 10.])
        } else {
            bounds([6., 0., 0.], [10., 24., 16.])
        };
        assert_eq!(registry.state(closed).collision, [barrier]);
        assert!(registry.state(open).collision.is_empty());
        assert_eq!(registry.toggled(open), Some(closed));
        let selection = &registry.state(open).selection;
        // Posts remain targetable from either end; folded leaves extend beyond the post plane.
        for edge in [1., 15.] {
            let point = if along_x {
                Vec3::new(edge, 8., 8.)
            } else {
                Vec3::new(8., 8., edge)
            };
            assert!(selection.iter().any(|b| (point / 16.).cmpge(b.min).all()
                && (point / 16.).cmple(b.max).all()));
        }
        let depth = if along_x { 2 } else { 0 };
        assert!(
            selection
                .iter()
                .any(|b| b.min[depth] < 0.25 || b.max[depth] > 0.75)
        );
        assert!(
            selection
                .iter()
                .all(|b| !b.intersects(&bounds([4., 0., 4.], [12., 16., 12.])))
        );
        for state in [closed, open] {
            let linked = registry.connected_state(fence, |_| Some(state));
            assert_eq!(
                registry.property(linked, "east"),
                Some(if along_x { "true" } else { "false" })
            );
            assert_eq!(
                registry.property(linked, "north"),
                Some(if along_x { "false" } else { "true" })
            );
        }
    }
}

#[test]
fn broken_content_exits_with_error() {
    let mut app = app_for("tests/fixtures/broken");
    run_until_settled(&mut app);
    assert!(matches!(app.should_exit(), Some(AppExit::Error(_))));
    let failure = app.world().resource::<ContentFailure>();
    assert_eq!(
        failure.0,
        "block `horizon:granite`: texture `horizon:block/granite` not found"
    );
    assert_eq!(
        *app.world().resource::<State<GameState>>().get(),
        GameState::Loading
    );
}

/// Readme and note files inside a pack are ignored.
#[test]
fn notes_files_in_pack_are_ignored() {
    let mut app = app_for("tests/fixtures/notes");
    run_until_settled(&mut app);
    assert_eq!(
        app.world()
            .get_resource::<ContentFailure>()
            .map(|f| f.0.clone()),
        None
    );
    assert_eq!(
        *app.world().resource::<State<GameState>>().get(),
        GameState::InGame
    );
}
