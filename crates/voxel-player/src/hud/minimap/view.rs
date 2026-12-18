//! North-up terrain, upright wildlife icons and an independent player heading marker.

use super::{
    ExploredMap,
    surface::{Pixel, Surface},
};
use crate::{AnimalTarget, CameraMode, InventoryMenu, LocalPlayer, Look};
use bevy::{
    asset::RenderAssetUsages,
    camera::visibility::VisibilitySystems,
    ecs::system::SystemParam,
    image::{ImageLoaderSettings, ImageSampler},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    window::PrimaryWindow,
};
use std::time::Duration;
use typed_builder::TypedBuilder;
use voxel_chunk::Biome;
use voxel_core::{AnimalKind, GameState};
use voxel_render::ShaderOptions;
use voxel_ui::theme::{EDGE_STRONG, RAIL, SHADOW_BAR};
use voxel_world::{Generator, RemoteWorld, Rock};

const VIEW: i32 = 96;
pub(super) const HALF: i32 = VIEW / 2 + 1;
const EDGE: usize = (2 * HALF) as usize;
const UNKNOWN: [u8; 3] = [0x17, 0x1f, 0x24];
// The game replication test checks this against AnimalPose::MAX_VISIBLE without a wire dependency.
const ANIMAL_SLOTS: usize = 24;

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
            Surface::Ice => Vec3::new(175., 202., 208.),
            Surface::Snow => Vec3::new(219., 227., 220.),
            Surface::Other => Vec3::new(136., 124., 112.),
            // Shade the original host swatch like other terrain, retaining gray for legacy stone.
            stone => Vec3::from_array(
                stone
                    .rock()
                    .map_or([135, 131, 124], Rock::srgb)
                    .map(f32::from),
            ),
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

/// Only the clipped content has a fixed extent. The frame sizes itself around that content.
#[derive(Component)]
struct MapClip;

/// The world-scoped HUD keeps the species textures alive even while all slots are hidden.
#[derive(Component, TypedBuilder)]
struct View {
    terrain: Entity,
    arrow: Entity,
    #[builder(default)]
    icons: Option<[Handle<Image>; AnimalKind::ALL.len()]>,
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

    /// Keep every marker in the terrain clip so it inherits the map's visibility and input policy.
    fn spawn(
        mut commands: Commands<'_, '_>,
        assets: Option<Res<'_, AssetServer>>,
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
                MapClip,
                // Keep the overscan, arrow and icons in one unrounded coordinate system.
                LayoutConfig {
                    use_rounding: false,
                },
                Node {
                    flex_shrink: 0.,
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
        // Shared centered anchors keep layout fixed. Sibling order puts the player on top.
        let marker = Node {
            position_type: PositionType::Absolute,
            top: percent(50),
            left: percent(50),
            margin: UiRect::all(px(-8)),
            width: px(16),
            height: px(16),
            ..default()
        };
        // A bare image store can still render the generated terrain and heading.
        let icons = assets.map(|assets| {
            AnimalIcon::spawn_pool(
                &mut commands,
                clip,
                &marker,
                &assets,
                &mut images,
            )
        });
        let arrow = commands
            .spawn((
                Name::new("Player heading"),
                ChildOf(clip),
                Pickable::IGNORE,
                marker,
                ImageNode::new(images.add(Self::arrow())),
            ))
            .id();
        commands.entity(frame).insert(
            Self::builder()
                .terrain(terrain)
                .arrow(arrow)
                .icons(icons)
                .build(),
        );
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

/// Retain the replica's generation as well as its index until the replica leaves the mirror.
#[derive(Component, PartialEq)]
struct AnimalIcon(Option<Entity>);

impl AnimalIcon {
    /// Create the fixed sibling order and pin all species images for the lifetime of this map.
    fn spawn_pool(
        commands: &mut Commands<'_, '_>,
        clip: Entity,
        marker: &Node,
        assets: &AssetServer,
        images: &mut Assets<Image>,
    ) -> [Handle<Image>; AnimalKind::ALL.len()] {
        for _ in 0..ANIMAL_SLOTS {
            commands.spawn((
                Self(None),
                Name::new("Minimap animal"),
                ChildOf(clip),
                Pickable::IGNORE,
                Visibility::Hidden,
                marker.clone(),
                ImageNode::default(),
            ));
        }
        AnimalKind::ALL.map(|kind| {
            let path = format!(
                "content/assets/horizon/textures/gui/minimap/{}.png",
                kind.name()
            );
            let icon = assets
                .load_builder()
                .with_settings(|settings: &mut ImageLoaderSettings| {
                    settings.sampler = ImageSampler::nearest();
                })
                .load(path);
            // Folder loading may already have decoded the pack with its default linear sampler.
            if let Some(mut image) = images.get_mut(&icon) {
                image.sampler = ImageSampler::nearest();
            }
            icon
        })
    }
}

type AnimalBody<'a> = (Entity, &'a AnimalTarget, &'a Transform, &'a Visibility);

/// Read the same presentation roots as interaction, including animals outside the camera frustum.
#[derive(SystemParam)]
struct Wildlife<'w, 's> {
    bodies: Query<
        'w,
        's,
        AnimalBody<'static>,
        (Without<View>, Without<AnimalIcon>),
    >,
    slots: Query<
        'w,
        's,
        (
            &'static mut AnimalIcon,
            &'static mut ImageNode,
            &'static mut UiTransform,
            &'static mut Visibility,
        ),
    >,
}

impl Wildlife<'_, '_> {
    /// Preserve sibling draw order across removals and reuse only unclaimed slots.
    fn draw(&mut self, view: &View, center: Vec2, scale: f32) {
        let Some(icons) = &view.icons else { return };
        // A later slot may already own the first body in query order after a swap removal.
        let mut owners = [None; ANIMAL_SLOTS];
        for (owner, (slot, ..)) in owners.iter_mut().zip(&self.slots) {
            *owner = slot.0;
        }
        let mut arrivals = self
            .bodies
            .iter()
            .filter(|(id, ..)| !owners.contains(&Some(*id)));
        let half = Vec2::splat(VIEW as f32 * 0.5);
        for (mut slot, mut image, mut pose, mut visibility) in &mut self.slots {
            let body = slot
                .0
                .and_then(|id| self.bodies.get(id).ok())
                .or_else(|| arrivals.next());
            slot.set_if_neq(AnimalIcon(body.map(|(id, ..)| id)));
            // Keep the binding while terrain or interpolation is pending, or the center is clipped.
            let Some((kind, position)) =
                body.and_then(|(_, target, body, visible)| {
                    let delta = body.translation.xz() * 0.5 - center;
                    (*visible != Visibility::Hidden
                        && delta.cmpge(-half).all()
                        && delta.cmplt(half).all())
                    .then_some((target.kind, delta * scale))
                })
            else {
                visibility.set_if_neq(Visibility::Hidden);
                continue;
            };
            let icon = icons.get(kind as usize).expect("registered species");
            if image.image != *icon {
                image.image = icon.clone();
            }
            pose.set_if_neq(UiTransform::from_translation(Val2::px(
                position.x, position.y,
            )));
            visibility.set_if_neq(Visibility::Inherited);
        }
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
        (&'static mut View, &'static mut Visibility),
        Without<AnimalIcon>,
    >,
    clip: Single<'w, 's, &'static mut Node, With<MapClip>>,
    parts: Query<
        'w,
        's,
        (&'static ImageNode, &'static mut UiTransform),
        Without<AnimalIcon>,
    >,
    wildlife: Wildlife<'w, 's>,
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
        let (mut view, mut visibility) = ctx.frame.into_inner();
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
        // A percentage of the frame would inherit its rounded border and padding at fractional DPI.
        if ctx.clip.width != px(size) {
            ctx.clip.width = px(size);
            ctx.clip.height = px(size);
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
        let window = ctx.map.window.unwrap_or(center).as_vec2();
        let offset = window - point;
        if offset.abs().max_element() > 2. {
            visibility.set_if_neq(Visibility::Hidden);
            return;
        }
        visibility.set_if_neq(Visibility::Inherited);
        // Match even a temporarily clamped scroll between two terrain uploads.
        let scale = size / VIEW as f32;
        let offset = offset.clamp(Vec2::NEG_ONE, Vec2::ONE);
        let shift = offset * scale;
        ctx.wildlife.draw(&view, window - offset, scale);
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
                    // A hidden slot must disappear with its frame before this render extraction.
                    .before(VisibilitySystems::VisibilityPropagate)
                    .run_if(any_with_component::<View>)
                    .run_if(resource_exists::<Assets<Image>>),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Tile, surface::AREA};
    use super::*;

    /// Rock swatches share the stone vote, then receive the usual relief and history shading.
    #[test]
    fn rock_colors_precede_slope_and_history() {
        let colors = Colors::new(None, true);
        let mut pixel = Pixel {
            height: 1,
            surface: Surface::Stone,
            biome: Biome::Plains,
        };
        let flat = |p| colors.rgb(p, true, IVec2::ZERO, None, None);
        assert_eq!(flat(pixel), [135, 131, 124]);
        assert_eq!(pixel.surface.rock(), None);
        for rock in Rock::ALL {
            pixel.surface = rock.into();
            assert_eq!(pixel.surface.vote(), Surface::Stone);
            assert_eq!(pixel.surface.rock(), Some(rock));
            assert_eq!(flat(pixel), rock.srgb());
        }
        pixel.surface = Surface::Slate;
        assert_eq!(flat(pixel), [89, 101, 114]);
        let shaded = |live, pos| colors.rgb(pixel, live, pos, Some(0), None);
        assert_eq!(shaded(true, IVec2::X), [92, 105, 118]);
        assert_eq!(shaded(false, IVec2::X), [57, 60, 63]);
        assert_eq!(shaded(false, IVec2::ZERO), [41, 43, 45]);
    }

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
