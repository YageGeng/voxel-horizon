//! North-up composition, subpixel scrolling and the independent player heading marker.

use super::{
    ExploredMap,
    surface::{Pixel, Surface},
};
use crate::{CameraMode, InventoryMenu, LocalPlayer, Look};
use bevy::{
    asset::RenderAssetUsages,
    ecs::system::SystemParam,
    image::ImageSampler,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    window::PrimaryWindow,
};
use std::time::Duration;
use typed_builder::TypedBuilder;
use voxel_chunk::Biome;
use voxel_core::GameState;
use voxel_render::ShaderOptions;
use voxel_ui::theme::{EDGE_STRONG, RAIL, SHADOW_BAR};
use voxel_world::{Generator, RemoteWorld};

const VIEW: i32 = 96;
pub(super) const HALF: i32 = VIEW / 2 + 1;
const EDGE: usize = (2 * HALF) as usize;
const UNKNOWN: [u8; 3] = [0x17, 0x1f, 0x24];

/// Convert biome swatches once per palette change, outside the viewport pixel loop.
#[derive(Default)]
struct Colors([[Vec3; 3]; Biome::ALL.len()]);

impl Colors {
    /// Read only the loaded palette. Classic worlds and missing swatches use the fixed inks.
    fn new(generator: Option<&Generator>, classic: bool) -> Self {
        let palette = generator
            .filter(|_| !classic)
            .and_then(|g| g.config().biome_colors.as_ref());
        let fixed =
            [[0x82, 0x94, 0x55], [0x49, 0x69, 0x4b], [0x48, 0x7f, 0x9b]];
        let linear = |[r, g, b]: [u8; 3]| {
            LinearRgba::from(Srgba::rgb_u8(r, g, b)).to_vec3()
        };
        Self(Biome::ALL.map(|biome| {
            let colors: [[u8; 3]; 3] =
                palette.map_or(fixed, |p| p[biome].into());
            std::array::from_fn(|i| {
                let base = linear(*fixed.get(i).expect("three map tints"));
                let tint = linear(*colors.get(i).expect("three pack tints"));
                (base.lerp(tint, 0.65).map(Srgba::gamma_function_inverse)
                    * 255.)
                    .round()
            })
        }))
    }

    /// Shade only known surfaces. History hatching is locked to the world, including negative cells.
    fn rgb(
        &self,
        pixel: Pixel,
        live: bool,
        pos: IVec2,
        north: Option<i16>,
        west: Option<i16>,
    ) -> [u8; 3] {
        let [grass, leaves, water] =
            *self.0.get(pixel.biome as usize).expect("registered biome");
        let mut rgb = match pixel.surface {
            Surface::Unknown => return UNKNOWN,
            Surface::Empty => Vec3::new(60., 66., 67.),
            Surface::Grass => grass,
            Surface::Leaves => leaves,
            Surface::Water => water,
            Surface::Earth => Vec3::new(138., 105., 76.),
            Surface::Wood => Vec3::new(179., 133., 85.),
            Surface::Sand => Vec3::new(207., 183., 127.),
            Surface::Stone => Vec3::new(135., 131., 124.),
            Surface::Ice => Vec3::new(175., 202., 208.),
            Surface::Snow => Vec3::new(219., 227., 220.),
            Surface::Other => Vec3::new(136., 124., 112.),
        };
        if !matches!(pixel.surface, Surface::Water | Surface::Empty) {
            let h = pixel.height;
            let slope =
                (2 * h - north.unwrap_or(h) - west.unwrap_or(h)).clamp(-3, 3);
            rgb *= 1. + f32::from(slope) * 0.035;
        }
        if !live {
            let gray = rgb.dot(Vec3::new(0.2126, 0.7152, 0.0722));
            rgb = rgb.lerp(Vec3::splat(gray), 0.6) * 0.58;
            if (i64::from(pos.x) + i64::from(pos.y)).rem_euclid(6) == 0 {
                rgb *= 0.72;
            }
        }
        rgb.round().as_u8vec3().to_array()
    }

    /// Carry north and west heights across tile seams; absent neighbors use the pixel's own height.
    fn compose(&self, map: &ExploredMap, center: IVec2, bytes: &mut [u8]) {
        let origin = center - IVec2::splat(HALF);
        let mut north = [None; EDGE];
        for (above, sample) in
            north.iter_mut().zip(map.row(origin - IVec2::Y, EDGE))
        {
            *above = sample.map(|(p, _)| p.height);
        }
        for (z, row) in bytes
            .as_chunks_mut::<{ EDGE * 4 }>()
            .0
            .iter_mut()
            .enumerate()
        {
            let first = origin + IVec2::new(0, z as i32);
            let mut samples = map.row(first - IVec2::X, EDGE + 1);
            let mut west = samples.next().flatten().map(|(p, _)| p.height);
            let pixels = north.iter_mut().zip(row.as_chunks_mut::<4>().0);
            for (x, ((above, out), sample)) in pixels.zip(samples).enumerate() {
                let pos = first + IVec2::new(x as i32, 0);
                let [r, g, b] = sample.map_or(UNKNOWN, |(p, live)| {
                    self.rgb(p, live, pos, *above, west)
                });
                out.copy_from_slice(&[r, g, b, 255]);
                west = sample.map(|(p, _)| p.height);
                *above = west;
            }
        }
    }
}

/// The world-scoped HUD owns its CPU scratch, palette and both texture handles.
#[derive(Component, TypedBuilder)]
struct View {
    terrain: Entity,
    arrow: Entity,
    #[builder(default)]
    composed: Option<Duration>,
    #[builder(default)]
    colors: Colors,
    #[builder(default = vec![0; EDGE * EDGE * 4])]
    scratch: Vec<u8>,
}

impl View {
    /// Build one nearest-neighbor sRGB texture, shared between the UI and its CPU update path.
    fn image(edge: usize, bytes: Vec<u8>) -> Image {
        let mut image = Image::new(
            Extent3d {
                width: edge as u32,
                height: edge as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            bytes,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        image.sampler = ImageSampler::nearest();
        image
    }

    /// Rasterize the four-sided arrow with a dark outline and a centered player dot.
    fn arrow() -> Image {
        let mut bytes = Vec::with_capacity(16 * 16 * 4);
        for y in 0..16 {
            for x in 0..16 {
                // Sample the outline on both sides of each texel so the three-pixel
                // center dot stays centered on this even-sized canvas.
                let mut covered = 0_u16;
                let mut fill = 0_u16;
                for sample in 0..16 {
                    let dx = (x as f32 + (sample % 4) as f32 * 0.25 + 0.125
                        - 8.)
                        .abs();
                    let y = y as f32 + (sample / 4) as f32 * 0.25 + 0.125;
                    let side = ((y - 1.) * 6. - dx * 13.) / 205_f32.sqrt();
                    let tail = (11. + 0.5 * dx - y) / 1.25_f32.sqrt();
                    let distance = side.min(tail);
                    covered += u16::from(distance >= -0.75);
                    fill += u16::from(
                        distance >= 0.75 && (dx > 1.5 || (y - 8.).abs() > 1.5),
                    );
                }
                let color = |edge: u16, ink: u16| {
                    ((edge * (covered - fill) + ink * fill) / covered.max(1))
                        as u8
                };
                bytes.extend([
                    color(32, 255),
                    color(38, 241),
                    color(41, 186),
                    (covered * 255 / 16) as u8,
                ]);
            }
        }
        Self::image(16, bytes)
    }

    /// Put the cropped image and marker in the same frame without adding a camera or input target.
    fn spawn(
        mut commands: Commands<'_, '_>,
        mut images: ResMut<'_, Assets<Image>>,
    ) {
        let frame = commands
            .spawn((
                Name::new("Explored minimap"),
                DespawnOnExit(GameState::InGame),
                Pickable::IGNORE,
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    right: px(16),
                    top: px(16),
                    border: UiRect::all(px(1)),
                    padding: UiRect::all(px(2)),
                    ..default()
                },
                BorderColor::all(EDGE_STRONG),
                BackgroundColor(RAIL),
                BoxShadow::new(SHADOW_BAR, px(0), px(3), px(0), px(4)),
            ))
            .id();
        let clip = commands
            .spawn((
                ChildOf(frame),
                Pickable::IGNORE,
                Node {
                    width: percent(100),
                    height: percent(100),
                    overflow: Overflow::clip(),
                    ..default()
                },
            ))
            .id();
        let pad = 100. / VIEW as f32;
        let texture = Self::image(
            EDGE,
            [UNKNOWN[0], UNKNOWN[1], UNKNOWN[2], 255].repeat(EDGE * EDGE),
        );
        let terrain = commands
            .spawn((
                Name::new("Explored surface"),
                ChildOf(clip),
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    left: percent(-pad),
                    top: percent(-pad),
                    width: percent(100. + 2. * pad),
                    height: percent(100. + 2. * pad),
                    ..default()
                },
                ImageNode::new(images.add(texture)),
            ))
            .id();
        let arrow = commands
            .spawn((
                Name::new("Player heading"),
                ChildOf(clip),
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    top: percent(50),
                    left: percent(50),
                    margin: UiRect::all(px(-8)),
                    width: px(16),
                    height: px(16),
                    ..default()
                },
                ImageNode::new(images.add(Self::arrow())),
            ))
            .id();
        commands
            .entity(frame)
            .insert(Self::builder().terrain(terrain).arrow(arrow).build());
    }

    /// Even changed columns can have identical visible colors. Swap storage only when
    /// the GPU needs new bytes, releasing the old contents with this HUD on world exit.
    fn redraw(
        &mut self,
        map: &mut ExploredMap,
        center: IVec2,
        now: Duration,
        node: &ImageNode,
        images: &mut Assets<Image>,
    ) {
        self.colors.compose(map, center, &mut self.scratch);
        if let Some(mut image) = images.get_mut(&node.image)
            && image.data.as_ref() != Some(&self.scratch)
            && let Some(bytes) = &mut image.data
        {
            std::mem::swap(bytes, &mut self.scratch);
        }
        map.window = Some(center);
        map.repaint = false;
        self.composed = Some(now);
    }
}

/// All view state is independent of the asynchronous task queue and input routing.
#[derive(SystemParam, TypedBuilder)]
struct DisplayMap<'w, 's> {
    map: ResMut<'w, ExploredMap>,
    images: ResMut<'w, Assets<Image>>,
    player:
        Single<'w, 's, (&'static Transform, &'static Look), With<LocalPlayer>>,
    frame: Single<
        'w,
        's,
        (
            &'static mut View,
            &'static mut Visibility,
            &'static mut Node,
        ),
    >,
    parts: Query<'w, 's, (&'static ImageNode, &'static mut UiTransform)>,
    window: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    #[builder(default)]
    scale: Option<Res<'w, UiScale>>,
    #[builder(default)]
    generator: Option<Res<'w, Generator>>,
    #[builder(default)]
    options: Option<Res<'w, ShaderOptions>>,
}

impl DisplayMap<'_, '_> {
    /// Scroll and rotate every frame, touching the image asset only on a visible change at 15 Hz.
    fn draw(
        mut ctx: DisplayMap<'_, '_>,
        menu: Res<'_, InventoryMenu>,
        mode: Res<'_, CameraMode>,
        time: Res<'_, Time<Real>>,
    ) {
        let (mut view, mut visibility, mut frame) = ctx.frame.into_inner();
        // A hidden view can wait many frames for its first upload. Initialize its
        // palette once and continue to track changes while the menu is open.
        if view.is_added()
            || ctx.options.as_ref().is_some_and(Res::is_changed)
            || ctx.generator.as_ref().is_some_and(Res::is_changed)
        {
            view.colors = Colors::new(
                ctx.generator.as_deref(),
                ctx.options.as_ref().is_some_and(|o| o.classic),
            );
            ctx.map.repaint = true;
        }
        if menu.is_open() || *mode != CameraMode::Player {
            visibility.set_if_neq(Visibility::Hidden);
            return;
        }
        let (feet, look) = *ctx.player;
        let point = feet.translation.xz() * 0.5;
        // Split at block precision first. Halving the signed block domain leaves
        // room for overscan at both world edges without wrapping across the map.
        let center = feet
            .translation
            .xz()
            .floor()
            .as_ivec2()
            .div_euclid(IVec2::splat(2));
        let now = time.elapsed();
        let small = ctx.window.single().is_ok_and(|w| {
            w.width().min(w.height()) / ctx.scale.as_ref().map_or(1., |s| s.0)
                < 720.
        });
        let size = if small { 144. } else { 192. };
        if frame.width != px(size + 6.) {
            frame.width = px(size + 6.);
            frame.height = px(size + 6.);
        }
        let Ok([(image, mut scroll), (_, mut arrow)]) =
            ctx.parts.get_many_mut([view.terrain, view.arrow])
        else {
            return;
        };
        if (ctx.map.repaint || ctx.map.window != Some(center))
            && view.composed.is_none_or(|last| {
                now.saturating_sub(last) >= Duration::from_secs_f64(1. / 15.)
            })
        {
            view.redraw(&mut ctx.map, center, now, image, &mut ctx.images);
        }
        // Keep the one-pixel overscan covered between uploads. Never show a previous teleport site.
        let offset = ctx.map.window.unwrap_or(center).as_vec2() - point;
        if offset.abs().max_element() > 2. {
            visibility.set_if_neq(Visibility::Hidden);
            return;
        }
        visibility.set_if_neq(Visibility::Inherited);
        let shift =
            offset.clamp(Vec2::NEG_ONE, Vec2::ONE) * (size / VIEW as f32);
        scroll.set_if_neq(UiTransform::from_translation(Val2::px(
            shift.x, shift.y,
        )));
        arrow.set_if_neq(UiTransform {
            rotation: Rot2::radians(-look.yaw),
            ..default()
        });
    }
}

/// Display an explored map independently of local player input and movement systems.
pub struct MinimapHud;

impl Plugin for MinimapHud {
    /// Only mirrored worlds get a map. Headless clients can run projection without image assets.
    fn build(&self, app: &mut App) {
        app.init_resource::<ExploredMap>()
            .add_systems(
                OnEnter(GameState::InGame),
                View::spawn
                    .run_if(resource_exists::<RemoteWorld>)
                    .run_if(resource_exists::<Assets<Image>>),
            )
            .add_systems(
                PostUpdate,
                DisplayMap::draw
                    .before(bevy::ui::UiSystems::Prepare)
                    .run_if(any_with_component::<View>)
                    .run_if(resource_exists::<Assets<Image>>),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Tile, surface::AREA};
    use super::*;

    /// A newly arrived western neighbor shades the seam. History stays anchored across scrolling.
    #[test]
    fn seam_shading_and_world_aligned_history() {
        let mut map = ExploredMap::default();
        let colors = Colors::new(None, true);
        let tile = |height| {
            Tile::builder()
                .current(true)
                .pixels(Some(Box::new(
                    [Pixel {
                        height,
                        surface: Surface::Grass,
                        biome: Biome::Plains,
                    }; AREA],
                )))
                .build()
        };
        map.tiles.insert(IVec2::ZERO, tile(1));
        let mut bytes = vec![0; EDGE * EDGE * 4];
        let rgb = |data: &[u8], x: usize, z: usize| {
            let i = (z * EDGE + x) * 4;
            [data[i], data[i + 1], data[i + 2]]
        };
        colors.compose(&map, IVec2::ZERO, &mut bytes);
        assert_eq!(rgb(&bytes, 49, 49), [130, 148, 85]);
        assert_eq!(rgb(&bytes, 48, 49), UNKNOWN);
        map.tiles.insert(IVec2::NEG_X, tile(0));
        colors.compose(&map, IVec2::ZERO, &mut bytes);
        assert_eq!(rgb(&bytes, 49, 49), [135, 153, 88]);
        map.retire(IVec2::NEG_X);
        colors.compose(&map, IVec2::ZERO, &mut bytes);
        // (-1,1) lies on a hatch. Its neighboring grass is dim but unhatched.
        let stripe = rgb(&bytes, 48, 50);
        let plain = rgb(&bytes, 48, 49);
        assert!(stripe[1] < plain[1] && plain[1] < 90);
        colors.compose(&map, IVec2::X, &mut bytes);
        assert_eq!(stripe, rgb(&bytes, 47, 50));
        assert_eq!(plain, rgb(&bytes, 47, 49));
    }
}
