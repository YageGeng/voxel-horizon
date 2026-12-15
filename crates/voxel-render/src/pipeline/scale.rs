//! Render scale: while the shader options render below native resolution, world cameras draw
//! into a smaller image that a present camera scales up with Catmull-Rom filtering, sharpens
//! and draws the interface over, at the target's own resolution.

use bevy::anti_alias::contrast_adaptive_sharpening::ContrastAdaptiveSharpening;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ImageRenderTarget, RenderTarget};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::ecs::system::SystemParam;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, TextureFormat};
use bevy::shader::ShaderRef;
use bevy::sprite_render::{Material2d, MeshMaterial2d};
use bevy::window::{PrimaryWindow, WindowRef};
use voxel_core::GameState;

use crate::{CameraEnvironment, ShaderOptions};

/// The smaller frame world cameras render into, present only while the world renders below
/// native resolution. While it exists its present camera draws the interface; otherwise the
/// active world camera does.
#[derive(Resource)]
pub struct ScaledFrame {
    /// The image world cameras render into.
    image: Handle<Image>,
    /// The image's size and the scale factor cameras render into it at.
    shape: FrameShape,
    /// The camera that scales the image up to the original target.
    present: Entity,
}

/// What the frame is rebuilt on: its size in pixels and the scale factor that keeps its
/// logical size the original target's.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameShape {
    /// The image's size in pixels.
    pixels: UVec2,
    /// The image target's scale factor: the original's times the render scale.
    scale_factor: f32,
}

/// A world camera's own target, kept while it renders into the [`ScaledFrame`].
#[derive(Component)]
struct ScaledTarget(RenderTarget);

/// The quad the present camera scales the frame up with.
#[derive(Component)]
struct PresentQuad;

/// Samples the scaled frame with a Catmull-Rom filter, sharper than bilinear.
#[derive(Asset, AsBindGroup, Clone, TypePath)]
pub(crate) struct UpscaleMaterial {
    /// The frame world cameras rendered.
    #[texture(0)]
    #[sampler(1)]
    frame: Handle<Image>,
}

impl Material2d for UpscaleMaterial {
    /// `render_scale.wesl`.
    fn fragment_shader() -> ShaderRef {
        "shaders/render_scale.wesl".into()
    }
}

/// A world camera as render scaling sees it: its order, target, kept own target and
/// projection.
type WorldCamera<'a> = (
    Entity,
    &'a Camera,
    &'a mut RenderTarget,
    Option<&'a ScaledTarget>,
    &'a mut Projection,
);

/// What render scaling reads and changes: the options, the frame, the world cameras and the
/// targets they draw to.
#[derive(SystemParam)]
pub(crate) struct ScaleContext<'w, 's> {
    commands: Commands<'w, 's>,
    options: Option<Res<'w, ShaderOptions>>,
    frame: Option<ResMut<'w, ScaledFrame>>,
    cameras: Query<'w, 's, WorldCamera<'static>, With<CameraEnvironment>>,
    windows: Query<'w, 's, &'static Window>,
    primary: Query<'w, 's, Entity, With<PrimaryWindow>>,
    quads: Query<
        'w,
        's,
        (
            &'static mut Transform,
            &'static MeshMaterial2d<UpscaleMaterial>,
        ),
        With<PresentQuad>,
    >,
    images: ResMut<'w, Assets<Image>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<UpscaleMaterial>>,
}

impl ScaledFrame {
    /// The frame for a target of `physical` pixels rendered at `scale`, partial pixels
    /// rounded up.
    #[must_use]
    pub(crate) fn size_for(physical: UVec2, scale: f32) -> UVec2 {
        (physical.as_vec2() * scale)
            .ceil()
            .as_uvec2()
            .max(UVec2::ONE)
    }

    /// Starts, resizes or ends the scaled frame as the render scale, the target's size and
    /// the world cameras change. Runs before Bevy computes camera targets, so a retargeted
    /// camera renders at its new size the same frame.
    pub(crate) fn follow(mut context: ScaleContext<'_, '_>) {
        context.follow();
    }

    /// Gives the interface to the present camera while scaled, otherwise to the active
    /// world camera, and takes it from every other camera; scenes without world cameras keep
    /// their own.
    pub fn assign_ui_camera(
        mut commands: Commands<'_, '_>,
        frame: Option<Res<'_, Self>>,
        cameras: Query<'_, '_, (Entity, &Camera), With<CameraEnvironment>>,
        marked: Query<'_, '_, Entity, With<IsDefaultUiCamera>>,
    ) {
        let owner = frame.map(|frame| frame.present).or_else(|| {
            cameras
                .iter()
                .find(|(_, camera)| camera.is_active)
                .map(|(entity, _)| entity)
        });
        let Some(owner) = owner else {
            return;
        };
        for entity in &marked {
            if entity != owner {
                commands.entity(entity).remove::<IsDefaultUiCamera>();
            }
        }
        if !marked.contains(owner) {
            commands.entity(owner).insert(IsDefaultUiCamera);
        }
    }
}

impl ScaleContext<'_, '_> {
    /// Makes the frame match the options and the world cameras' target.
    fn follow(&mut self) {
        let scale = self.options.as_ref().map_or(1., |o| o.post.render_scale);
        // Every world camera draws to the same target; scaled ones remember it.
        let original =
            self.cameras.iter().next().map(|(_, _, target, kept, _)| {
                kept.map_or_else(|| target.clone(), |kept| kept.0.clone())
            });
        let Some(original) = original.filter(|_| scale < 1.) else {
            self.stop();
            return;
        };
        let Some((physical, factor)) = self.target_size(&original) else {
            return;
        };
        let shape = FrameShape {
            pixels: ScaledFrame::size_for(physical, scale),
            scale_factor: factor * scale,
        };
        let logical = physical.as_vec2() / factor;
        let (image, reshaped) = match self.frame.as_deref() {
            Some(frame) if frame.shape == shape => (frame.image.clone(), false),
            Some(frame) => {
                let old = frame.image.clone();
                (self.rebuild(&old, shape, logical), true)
            },
            None => (self.start(&original, shape, logical), true),
        };
        if reshaped {
            tracing::info!(
                "world renders at {}x{} for a {}x{} target",
                shape.pixels.x,
                shape.pixels.y,
                physical.x,
                physical.y
            );
        }
        self.retarget(&image, shape.scale_factor);
        self.sharpen_if_changed();
    }

    /// A new frame image of `pixels`, filtered linearly for the upscale.
    fn frame_image(&mut self, pixels: UVec2) -> Handle<Image> {
        let mut image = Image::new_target_texture(
            pixels.x,
            pixels.y,
            // The main world cannot see the swapchain's format; this is the standard target's.
            TextureFormat::Rgba8UnormSrgb,
            None,
        );
        image.sampler = ImageSampler::linear();
        self.images.add(image)
    }

    /// Creates the frame of `shape` and the present camera drawing it to `original`, whose
    /// logical size is `logical`, and returns the frame image.
    fn start(
        &mut self,
        original: &RenderTarget,
        shape: FrameShape,
        logical: Vec2,
    ) -> Handle<Image> {
        // The world frame already contains the selection outline. Projecting it
        // again through Camera2d draws a second, pixel-sized box over the HUD.
        const PRESENT_LAYER: RenderLayers = RenderLayers::layer(1);
        let image = self.frame_image(shape.pixels);
        let order = self
            .cameras
            .iter()
            .map(|(_, camera, ..)| camera.order)
            .max()
            .unwrap_or_default();
        let quad = self.meshes.add(Rectangle::new(1., 1.));
        let material = self.materials.add(UpscaleMaterial {
            frame: image.clone(),
        });
        let present = self
            .commands
            .spawn((
                Camera2d,
                PRESENT_LAYER,
                Camera {
                    order: order + 1,
                    ..default()
                },
                original.clone(),
                Msaa::Off,
                Tonemapping::None,
                DebandDither::Disabled,
                DespawnOnExit(GameState::InGame),
            ))
            .with_child((
                Mesh2d(quad),
                PRESENT_LAYER,
                MeshMaterial2d(material),
                Transform::from_scale(logical.extend(1.)),
                PresentQuad,
            ))
            .id();
        self.commands.insert_resource(ScaledFrame {
            image: image.clone(),
            shape,
            present,
        });
        self.sharpen(present);
        image
    }

    /// Replaces the frame image `old` with one of the new `shape` and points the upscale at
    /// it, sized for a target of `logical` size. A new image rather than a resized one:
    /// materials bind their textures once, so only a changed material picks up the new
    /// texture.
    fn rebuild(
        &mut self,
        old: &Handle<Image>,
        shape: FrameShape,
        logical: Vec2,
    ) -> Handle<Image> {
        let image = self.frame_image(shape.pixels);
        for (mut transform, material) in &mut self.quads {
            transform.scale = logical.extend(1.);
            if let Some(mut upscale) = self.materials.get_mut(&material.0) {
                upscale.frame = image.clone();
            }
        }
        self.images.remove(old);
        if let Some(frame) = self.frame.as_deref_mut() {
            frame.image = image.clone();
            frame.shape = shape;
        }
        image
    }

    /// Points world cameras not yet drawing into `image` at it, kept at `factor` so its
    /// logical size is the original's, remembering each camera's own target. Marks their
    /// projections changed, because Bevy recomputes a camera's target size only on that.
    fn retarget(&mut self, image: &Handle<Image>, factor: f32) {
        let frame = ImageRenderTarget {
            handle: image.clone(),
            scale_factor: factor,
        };
        for (entity, _, mut target, kept, mut projection) in &mut self.cameras {
            if matches!(&*target, RenderTarget::Image(current) if *current == frame)
            {
                continue;
            }
            if kept.is_none() {
                self.commands
                    .entity(entity)
                    .insert(ScaledTarget(target.clone()));
            }
            *target = RenderTarget::Image(frame.clone());
            projection.set_changed();
        }
    }

    /// Restores every world camera's own target and removes the frame and its present camera.
    fn stop(&mut self) {
        let Some(frame) = self.frame.as_deref() else {
            return;
        };
        let (present, image) = (frame.present, frame.image.clone());
        for (entity, _, mut target, kept, mut projection) in &mut self.cameras {
            if let Some(kept) = kept {
                *target = kept.0.clone();
                projection.set_changed();
                self.commands.entity(entity).remove::<ScaledTarget>();
            }
        }
        self.commands.entity(present).try_despawn();
        self.commands.remove_resource::<ScaledFrame>();
        self.images.remove(&image);
        tracing::info!("world renders at native resolution");
    }

    /// The physical size and scale factor of `target`, once its window or image exists.
    fn target_size(&self, target: &RenderTarget) -> Option<(UVec2, f32)> {
        match target {
            RenderTarget::Window(window) => {
                let entity = match window {
                    WindowRef::Primary => self.primary.single().ok()?,
                    WindowRef::Entity(entity) => *entity,
                };
                let window = self.windows.get(entity).ok()?;
                Some((window.physical_size(), window.scale_factor()))
            },
            RenderTarget::Image(image) => self
                .images
                .get(&image.handle)
                .map(|stored| (stored.size(), image.scale_factor)),
            _ => None,
        }
    }

    /// Sharpens the present camera's output with the options' strength after they change.
    fn sharpen_if_changed(&mut self) {
        let changed = self.options.as_ref().is_some_and(|o| o.is_changed());
        if let Some(present) = self.frame.as_deref().map(|frame| frame.present)
            && changed
        {
            self.sharpen(present);
        }
    }

    /// Gives `present` the options' sharpening, or none at zero strength.
    fn sharpen(&mut self, present: Entity) {
        let strength = self.options.as_ref().map_or(0., |o| o.post.sharpening);
        let mut camera = self.commands.entity(present);
        if strength > 0. {
            camera.insert(ContrastAdaptiveSharpening {
                enabled: true,
                sharpening_strength: strength,
                denoise: false,
            });
        } else {
            camera.remove::<ContrastAdaptiveSharpening>();
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::anti_alias::contrast_adaptive_sharpening::ContrastAdaptiveSharpening;
    use bevy::camera::{ImageRenderTarget, RenderTarget};
    use bevy::window::{PrimaryWindow, WindowResolution};

    use super::*;
    use crate::{CameraEnvironment, ShaderOptions, ShaderProfile};

    /// An app running render scaling on a 3200×2000 window at scale factor 2, with a player
    /// and a spectator world camera, the player's active.
    fn scale_app() -> (App, [Entity; 2]) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<Mesh>()
            .init_asset::<UpscaleMaterial>()
            .insert_resource(ShaderProfile::High.options())
            .add_systems(
                PostUpdate,
                (ScaledFrame::follow, ScaledFrame::assign_ui_camera).chain(),
            );
        let mut resolution = WindowResolution::new(3200, 2000);
        resolution.set_scale_factor_override(Some(2.0));
        app.world_mut().spawn((
            Window {
                resolution,
                ..default()
            },
            PrimaryWindow,
        ));
        let camera = |app: &mut App, active: bool| {
            app.world_mut()
                .spawn((
                    Camera {
                        is_active: active,
                        ..default()
                    },
                    RenderTarget::default(),
                    Projection::default(),
                    CameraEnvironment::default(),
                ))
                .id()
        };
        let cameras = [camera(&mut app, true), camera(&mut app, false)];
        app.world_mut()
            .entity_mut(cameras[0])
            .insert(IsDefaultUiCamera);
        (app, cameras)
    }

    /// Sets the render scale and runs a frame.
    fn rescale(app: &mut App, scale: f32) {
        app.world_mut()
            .resource_mut::<ShaderOptions>()
            .post
            .render_scale = scale;
        app.update();
    }

    /// The cameras carrying the UI marker.
    fn ui_cameras(app: &mut App) -> Vec<Entity> {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<IsDefaultUiCamera>>()
            .iter(world)
            .collect()
    }

    /// The image a world camera renders into, if any.
    fn image_target(app: &App, camera: Entity) -> Option<ImageRenderTarget> {
        match app.world().get::<RenderTarget>(camera) {
            Some(RenderTarget::Image(image)) => Some(image.clone()),
            _ => None,
        }
    }

    /// Frames round partial pixels up.
    #[test]
    fn frame_size_rounds_up() {
        assert_eq!(
            ScaledFrame::size_for(UVec2::new(3200, 2000), 0.75),
            UVec2::new(2400, 1500)
        );
        assert_eq!(
            ScaledFrame::size_for(UVec2::new(1001, 601), 0.5),
            UVec2::new(501, 301)
        );
    }

    /// The scaled image's scale factor keeps its logical size the window's, so cursor
    /// positions need no conversion.
    #[test]
    fn scaled_target_keeps_logical_size() {
        let (mut app, [player, _]) = scale_app();
        rescale(&mut app, 0.75);
        let target = image_target(&app, player).expect("scaled target");
        assert!((target.scale_factor - 1.5).abs() < 1e-6, "{target:?}");
        let frame = app.world().resource::<ScaledFrame>();
        assert_eq!(frame.shape.pixels, UVec2::new(2400, 1500));
        let image = app
            .world()
            .resource::<Assets<Image>>()
            .get(&frame.image)
            .expect("frame image");
        assert_eq!(image.size(), UVec2::new(2400, 1500));
        assert_eq!(
            image.size().as_vec2() / target.scale_factor,
            Vec2::new(1600., 1000.)
        );
    }

    /// Scaling hands the UI to the present camera and sharpening with it; turning it off
    /// restores each camera's own target and hands the UI back, and turning it on again
    /// rescales cameras switched or spawned meanwhile.
    #[test]
    fn scaling_toggles_leave_one_ui_camera() {
        let (mut app, [player, spectator]) = scale_app();
        rescale(&mut app, 0.75);
        let present = app.world().resource::<ScaledFrame>().present;
        assert_eq!(ui_cameras(&mut app), [present]);
        assert!(
            app.world()
                .get::<ContrastAdaptiveSharpening>(present)
                .is_some()
        );
        assert!(image_target(&app, spectator).is_some());
        let projection_tick = |app: &App, camera: Entity| {
            app.world()
                .entity(camera)
                .get_ref::<Projection>()
                .expect("projection")
                .last_changed()
        };
        let before = projection_tick(&app, player);
        rescale(&mut app, 1.0);
        assert!(app.world().get_resource::<ScaledFrame>().is_none());
        assert!(app.world().get_entity(present).is_err());
        assert!(image_target(&app, player).is_none());
        assert!(matches!(
            app.world().get::<RenderTarget>(player),
            Some(RenderTarget::Window(_))
        ));
        // Bevy resizes a camera's target only when its projection changed.
        assert!(
            projection_tick(&app, player)
                .is_newer_than(before, app.world().read_change_tick())
        );
        assert_eq!(ui_cameras(&mut app), [player]);
        // Switch to the spectator and spawn a third world camera while scaled.
        for (camera, active) in [(player, false), (spectator, true)] {
            app.world_mut()
                .get_mut::<Camera>(camera)
                .expect("camera")
                .is_active = active;
        }
        rescale(&mut app, 0.75);
        let late = app
            .world_mut()
            .spawn((
                Camera::default(),
                RenderTarget::default(),
                Projection::default(),
                CameraEnvironment::default(),
                IsDefaultUiCamera,
            ))
            .id();
        app.update();
        let present = app.world().resource::<ScaledFrame>().present;
        assert_eq!(ui_cameras(&mut app), [present]);
        assert!(image_target(&app, late).is_some());
        rescale(&mut app, 1.0);
        assert_eq!(ui_cameras(&mut app), [spectator]);
        // Leaving the world takes the frame and the present camera with it.
        rescale(&mut app, 0.75);
        let present = app.world().resource::<ScaledFrame>().present;
        for camera in [player, spectator, late] {
            app.world_mut().despawn(camera);
        }
        app.update();
        assert!(app.world().get_resource::<ScaledFrame>().is_none());
        assert!(app.world().get_entity(present).is_err());
    }

    /// A scaled frame already contains the world outline. Its 2D pass must only see the quad.
    #[test]
    fn presentation_does_not_project_world_outlines_a_second_time() {
        let (mut app, _) = scale_app();
        rescale(&mut app, 0.75);
        let world = app.world_mut();
        let present = world.resource::<ScaledFrame>().present;
        let quad = world
            .query_filtered::<Entity, With<PresentQuad>>()
            .single(world)
            .expect("upscale quad");
        let camera = world.get::<RenderLayers>(present).unwrap_or_default();
        let image = world.get::<RenderLayers>(quad).unwrap_or_default();
        assert!(camera.intersects(image));
        assert!(!camera.intersects(&GizmoConfig::default().render_layers));
    }

    /// Moving to a display of another scale factor keeps the frame's logical size the
    /// window's, so cursor picking stays aligned.
    #[test]
    fn frame_follows_the_scale_factor() {
        let (mut app, [player, _]) = scale_app();
        rescale(&mut app, 0.75);
        let world = app.world_mut();
        let mut window = world
            .query_filtered::<&mut Window, With<PrimaryWindow>>()
            .single_mut(world)
            .expect("primary window");
        window.resolution.set_scale_factor_override(Some(1.0));
        app.update();
        let target = image_target(&app, player).expect("scaled target");
        assert!((target.scale_factor - 0.75).abs() < 1e-6, "{target:?}");
    }

    /// Resizing the window rebuilds the frame at the new size.
    #[test]
    fn frame_follows_target_size() {
        let (mut app, _) = scale_app();
        rescale(&mut app, 0.5);
        let world = app.world_mut();
        let mut window = world
            .query_filtered::<&mut Window, With<PrimaryWindow>>()
            .single_mut(world)
            .expect("primary window");
        window.resolution.set_physical_resolution(1000, 800);
        app.update();
        let frame = app.world().resource::<ScaledFrame>();
        assert_eq!(frame.shape.pixels, UVec2::new(500, 400));
        let image = app
            .world()
            .resource::<Assets<Image>>()
            .get(&frame.image)
            .expect("frame image");
        assert_eq!(image.size(), UVec2::new(500, 400));
    }
}
