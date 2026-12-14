//! Keeps per-camera atmosphere lookup tables and generated light probes valid across camera switches,
//! and refreshes the filtered sky probes only every few frames.

use bevy::light::AtmosphereEnvironmentMapLight;
use bevy::pbr::generate::RenderEnvironmentMap;
use bevy::pbr::{AtmosphereSettings, resources::AtmosphereTextures};
use bevy::prelude::*;
use bevy::render::sync_world::RenderEntity;
use bevy::render::texture::CachedTexture;
use bevy::render::{
    Extract, ExtractSchedule, Render, RenderApp, RenderSystems,
};

use super::CameraEnvironment;

/// Excludes an inactive render-world camera from Bevy's atmosphere and probe queries.
#[derive(Component)]
pub struct InactiveSkyView;

impl InactiveSkyView {
    /// Bevy chooses its probe LUTs from the first extracted atmosphere, including inactive cameras.
    fn extract(
        mut commands: Commands<'_, '_>,
        cameras: Extract<
            '_,
            '_,
            Query<'_, '_, (RenderEntity, &Camera), With<CameraEnvironment>>,
        >,
        inactive: Query<'_, '_, (), With<Self>>,
    ) {
        for (view, camera) in &cameras {
            if camera.is_active && inactive.contains(view) {
                commands.entity(view).remove::<Self>();
                tracing::debug!("activated sky view {}", view);
            } else if !camera.is_active && !inactive.contains(view) {
                commands.entity(view).insert(Self);
                tracing::debug!("suspended sky view {}", view);
            }
        }
    }
}

/// Dimensions of the LUTs used to build the probe's render-world bindings.
#[derive(Component, PartialEq, Eq)]
struct SkyLutLayout([UVec2; 3], UVec3);

impl From<&AtmosphereSettings> for SkyLutLayout {
    /// Reads only texture dimensions, so changing sample counts keeps all existing images.
    fn from(settings: &AtmosphereSettings) -> Self {
        Self(
            [
                settings.transmittance_lut_size,
                settings.multiscattering_lut_size,
                settings.sky_view_lut_size,
            ],
            settings.aerial_view_lut_size,
        )
    }
}

/// Settings mutations that may introduce a new set of probe texture bindings.
type UpdatedProbeLayout = (
    With<CameraEnvironment>,
    Or<(
        Added<CameraEnvironment>,
        Changed<AtmosphereSettings>,
        Added<AtmosphereEnvironmentMapLight>,
    )>,
);

impl SkyLutLayout {
    /// Instructs Bevy to rebuild its private probe bindings when authored LUT dimensions change.
    fn sync(
        mut commands: Commands<'_, '_>,
        cameras: Query<
            '_,
            '_,
            (
                Entity,
                &AtmosphereSettings,
                &AtmosphereEnvironmentMapLight,
                Option<&Self>,
            ),
            UpdatedProbeLayout,
        >,
    ) {
        for (entity, settings, light, previous) in &cameras {
            let layout = Self::from(settings);
            if previous == Some(&layout) {
                continue;
            }
            let mut camera = commands.entity(entity);
            if previous.is_some() {
                tracing::debug!(
                    "rebuilding sky probe on camera {} after its LUT dimensions changed",
                    entity
                );
                camera.insert(light.clone());
            }
            camera.insert(layout);
        }
    }
}

/// The four LUT views borrowed by Bevy's probe stay valid across texture-cache eviction.
#[derive(Component)]
pub struct SkyProbeLuts([CachedTexture; 4]);

impl SkyProbeLuts {
    /// Reuses the LUTs already bound to this probe when its camera returns from dormancy.
    fn retain(
        insert: On<'_, '_, Insert<AtmosphereTextures>>,
        mut views: Query<
            '_,
            '_,
            (&mut AtmosphereTextures, Option<&mut Self>),
            With<CameraEnvironment>,
        >,
        mut commands: Commands<'_, '_>,
    ) {
        let Ok((textures, retained)) = views.get_mut(insert.entity) else {
            return;
        };
        let textures = textures.into_inner();
        let incoming = [
            &mut textures.transmittance_lut,
            &mut textures.multiscattering_lut,
            &mut textures.sky_view_lut,
            &mut textures.aerial_view_lut,
        ];
        if let Some(mut retained) = retained {
            // The renderer's texture pool can evict a size while the other camera uses different LUT sizes.
            for (current, original) in incoming.into_iter().zip(&mut retained.0)
            {
                if current.texture.id() != original.texture.id() {
                    if current.texture.size() == original.texture.size() {
                        current.clone_from(original);
                    } else {
                        // The author resized this LUT; the new probe will bind the new texture.
                        original.clone_from(current);
                    }
                }
            }
        } else {
            commands
                .entity(insert.entity)
                .insert(Self(incoming.map(|texture| texture.clone())));
        }
    }
}

/// How old a view's filtered sky probe is, in frames. Bevy filters a generated environment
/// map every frame, which cost an integrated GPU almost a tenth of its frame and still costs
/// a discrete one about 0.6 ms per refresh, while the sky it holds changes over minutes;
/// views refresh it every [`Self::INTERVAL`] frames instead.
#[derive(Component, Debug, Default)]
pub(crate) struct SkyProbeAge(u32);

impl SkyProbeAge {
    /// Frames between refreshes of a view's filtered sky probe: about half a second at
    /// 60 FPS, still far quicker than the sky's colors move.
    const INTERVAL: u32 = 32;

    /// Whether this frame refreshes the probe, starting with the first, and counts the frame.
    fn refreshes(&mut self) -> bool {
        let fresh = self.0 == 0;
        self.0 = (self.0 + 1) % Self::INTERVAL;
        fresh
    }

    /// Keeps Bevy from filtering each view's sky probe, extracted again every frame, except
    /// on refresh frames: without its render-world environment map, the view's probe keeps the
    /// maps it filtered last. A view whose probe is gone, as while shaders are off, forgets
    /// its age, so a new probe, whose maps start empty, filters on its first frame.
    fn throttle(
        mut commands: Commands<'_, '_>,
        mut views: Query<
            '_,
            '_,
            (Entity, Option<&mut Self>),
            With<RenderEnvironmentMap>,
        >,
        gone: Query<
            '_,
            '_,
            Entity,
            (With<Self>, Without<RenderEnvironmentMap>),
        >,
    ) {
        for entity in &gone {
            commands.entity(entity).remove::<Self>();
        }
        for (entity, age) in &mut views {
            let refreshes = match age {
                Some(mut age) => age.refreshes(),
                None => {
                    // A new view refreshes on its first frame, which this one counts.
                    commands.entity(entity).insert(Self(1));
                    true
                },
            };
            if !refreshes {
                commands.entity(entity).remove::<RenderEnvironmentMap>();
            }
        }
    }
}

/// Keeps generated lighting on its authoring camera, selects only active render views and
/// refreshes their sky probes every few frames.
pub(crate) struct SkyProbePlugin;

impl Plugin for SkyProbePlugin {
    /// Installs view selection before Bevy prepares the atmosphere and its light probes.
    fn build(&self, app: &mut App) {
        app.add_systems(PostUpdate, SkyLutLayout::sync);
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app
                .world_mut()
                .register_disabling_component::<InactiveSkyView>();
            render_app
                .add_systems(ExtractSchedule, InactiveSkyView::extract)
                // After the extracted environment maps land, before Bevy prepares to filter
                // them.
                .add_systems(
                    Render,
                    SkyProbeAge::throttle.in_set(RenderSystems::PrepareViews),
                )
                .add_observer(SkyProbeLuts::retain);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use bevy::ecs::schedule::{ScheduleLabel, SystemSet};
    use bevy::extract::ExtractPlugin;
    use bevy::light::{
        Atmosphere, EnvironmentMapLight, GeneratedEnvironmentMapLight,
    };
    use bevy::pbr::{
        AtmospherePlugin, ExtractedAtmosphere,
        generate::generate_environment_map_light,
    };
    use bevy::render::extract_component::ExtractComponentPlugin;
    use bevy::render::sync_world::MainEntity;
    use bevy::render::{Render, RenderSystems};

    /// A view refreshes its sky probe on its first frame and every interval after.
    #[test]
    fn sky_probes_refresh_once_per_interval() {
        let mut age = SkyProbeAge::default();
        let interval = SkyProbeAge::INTERVAL as usize;
        let refreshed: Vec<usize> =
            (0..=2 * interval).filter(|_| age.refreshes()).collect();
        assert_eq!(refreshed, [0, interval, 2 * interval]);
    }

    /// A view whose sky probe went away, as while shaders are off, forgets its age, so the
    /// probe that comes back filters on its first frame instead of up to an interval late.
    #[test]
    fn views_without_a_probe_forget_their_age() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let view = world.spawn(SkyProbeAge(3)).id();
        world.run_system_once(SkyProbeAge::throttle).unwrap();
        assert!(world.get::<SkyProbeAge>(view).is_none());
    }

    /// A round trip through the spectator keeps both cameras' generated cubemaps and sky settings.
    #[test]
    fn switching_cameras_reuses_each_sky_probe() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<Shader>()
            .add_plugins(AtmospherePlugin)
            .add_plugins(ExtractPlugin::<RenderApp>::new(
                |_, _| {},
                Render::base_schedule,
                Render.intern(),
                RenderSystems::ExtractCommands.intern(),
                RenderSystems::PostCleanup.intern(),
            ))
            .add_plugins(ExtractComponentPlugin::<CameraEnvironment>::default())
            .add_systems(Update, generate_environment_map_light)
            .add_plugins(SkyProbePlugin);

        let render = app.sub_app_mut(RenderApp);
        render.update_schedule = Some(Render.intern());
        render.add_systems(ExtractSchedule, bevy::pbr::extract_atmosphere);
        app.world_mut().spawn(Atmosphere::earth(Handle::default()));
        let cameras =
            [(true, 32, 11), (false, 64, 23)].map(|(active, size, samples)| {
                app.world_mut()
                    .spawn((
                        Camera3d::default(),
                        Camera {
                            is_active: active,
                            ..default()
                        },
                        CameraEnvironment::default(),
                        AtmosphereSettings {
                            sky_view_lut_samples: samples,
                            ..default()
                        },
                        AtmosphereEnvironmentMapLight {
                            size: UVec2::splat(size),
                            intensity: size as f32,
                            ..default()
                        },
                    ))
                    .id()
            });
        // Capture Bevy's actual generated assets before camera activation starts switching.
        app.world_mut().run_schedule(Update);
        let probe = |world: &World, camera| {
            let source = world.get::<GeneratedEnvironmentMapLight>(camera)?;
            let filtered = world.get::<EnvironmentMapLight>(camera)?;
            Some((
                source.environment_map.id(),
                filtered.diffuse_map.id(),
                filtered.specular_map.id(),
            ))
        };
        let original = cameras.map(|camera| {
            probe(app.world(), camera).expect("generated sky probe")
        });
        for active in [0, 1, 0] {
            for (index, camera) in cameras.iter().enumerate() {
                app.world_mut()
                    .get_mut::<Camera>(*camera)
                    .expect("camera")
                    .is_active = index == active;
            }
            app.update();
            for (index, camera) in cameras.iter().enumerate() {
                assert_eq!(
                    probe(app.world(), *camera),
                    Some(original[index]),
                    "sky probe assets changed for camera {index}"
                );
            }
            let camera = cameras[active];
            // This is the same default-filtered atmosphere query that Bevy uses to choose a probe's LUT source.
            let render = app.sub_app_mut(RenderApp).world_mut();
            let mut views = render
                .query_filtered::<MainEntity, With<ExtractedAtmosphere>>();
            assert_eq!(views.iter(render).collect::<Vec<_>>(), [camera]);
            let settings = app
                .world()
                .get::<AtmosphereSettings>(camera)
                .expect("active sky");
            assert_eq!(settings.sky_view_lut_samples, [11, 23][active]);
            let light = app
                .world()
                .get::<EnvironmentMapLight>(camera)
                .expect("active sampled light");
            assert!(
                (light.intensity - [32., 64.][active]).abs() < f32::EPSILON
            );
        }
        // A dormant world camera may be repurposed as a normal Bevy camera with an atmosphere.
        let [player, spectator] = cameras;
        app.world_mut()
            .entity_mut(spectator)
            .remove::<CameraEnvironment>();
        app.world_mut()
            .get_mut::<Camera>(spectator)
            .unwrap()
            .is_active = true;
        app.world_mut().get_mut::<Camera>(player).unwrap().is_active = false;
        app.update();
        let render = app.sub_app_mut(RenderApp).world_mut();
        let mut views =
            render.query_filtered::<MainEntity, With<ExtractedAtmosphere>>();
        assert_eq!(views.iter(render).collect::<Vec<_>>(), [spectator]);
    }
}
