//! The camera sample drives precipitation while the forecast texture covers the landscape.
use crate::{
    CameraEnvironment, DayTimeVisuals, ImageLayer, SkyFrame, SkyLight,
};
use bevy::{
    asset::RenderAssetUsages,
    camera::visibility::NoFrustumCulling,
    ecs::system::SystemParam,
    image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor},
    light::NotShadowCaster,
    prelude::*,
    render::{
        extract_resource::ExtractResource,
        render_resource::{
            AsBindGroup, Extent3d, TextureDimension, TextureFormat,
        },
        storage::ShaderBuffer,
    },
    shader::ShaderRef,
};
use typed_builder::TypedBuilder;
use voxel_core::{Lightning, Weather, WeatherGrid, WeatherKey};

/// The simulation owns the field. This view additionally knows the eye's shelter,
/// the precipitation phase and the strongest visible lightning stroke.
#[derive(
    Resource,
    ExtractResource,
    Clone,
    Copy,
    Default,
    Debug,
    PartialEq,
    TypedBuilder,
)]
#[extract_app(bevy::render::RenderApp)]
pub struct WeatherFrame {
    pub air: Weather,
    pub drift: Vec2,
    pub snowy: bool,
    pub exposed: bool,
    pub flash: f32,
    #[builder(default)]
    pub bolt: Option<Lightning>,
}

impl WeatherFrame {
    // Only the visual noise wraps. Weather cells keep their absolute coordinates.
    const CLOUD_PERIOD: f64 = 16_384.;

    /// Derive the same translation for all viewers at a given world time.
    /// Wind adds a local offset without accumulating a per-client history.
    pub fn cloud_drift(air: Weather, ticks: f64) -> Vec2 {
        // A cloudless observer can still see a moving bank in another cell.
        let travel = voxel_core::solar_seconds(ticks) * Weather::ADVECTION;
        Vec2::splat(travel.rem_euclid(Self::CLOUD_PERIOD) as f32)
            - air.wind * 0.65
    }

    /// Cloud extinction removes the direct beam first. Retain diffuse skylight
    /// so the darkest thunderstorm still reveals the terrain silhouette.
    pub fn transmission(self) -> f32 {
        (1. - 0.74 * self.air.cloud.powi(2)) * (1. - 0.64 * self.air.rain)
    }
}

/// Scene-owned forecast. It also serves headless observers without creating GPU assets.
#[derive(Default, Resource)]
pub struct ForecastCache {
    grid: Option<Box<WeatherGrid>>,
    /// Maximum cloud and rain over both planes, including same-key corrections.
    peak: Vec2,
}

/// Renderer-owned bindings live across world changes, including the baked cloud lattice.
#[derive(Resource, TypedBuilder)]
pub struct WeatherMap {
    pub image: Handle<Image>,
    pub params: Handle<ShaderBuffer>,
    pub noise: Handle<Image>,
    pub rain: Handle<Image>,
}

impl FromWorld for WeatherMap {
    /// Allocate real handles once per renderer, independently of world-entry materials.
    fn from_world(world: &mut World) -> Self {
        world.resource_scope(|world, mut images: Mut<'_, Assets<Image>>| {
            Self::new(
                &mut images,
                &mut world.resource_mut::<Assets<ShaderBuffer>>(),
            )
        })
    }
}

impl WeatherMap {
    /// Allocate the two forecast planes once. Linear 3D filtering blends space and time
    /// in one fetch, and half floats preserve signed wind without a second quantizer.
    pub(crate) fn new(
        images: &mut Assets<Image>,
        buffers: &mut Assets<ShaderBuffer>,
    ) -> Self {
        let mut image = Image::new_fill(
            Extent3d {
                width: WeatherGrid::SIDE as u32,
                height: WeatherGrid::SIDE as u32,
                depth_or_array_layers: 2,
            },
            TextureDimension::D3,
            &[0; 8],
            TextureFormat::Rgba16Float,
            RenderAssetUsages::all(),
        );
        image.sampler = ImageSampler::linear();
        let mut params =
            ShaderBuffer::new(vec![Vec4::ZERO; 2], RenderAssetUsages::all());
        params.label = "weather window".into();
        Self::builder()
            .image(images.add(image))
            .params(buffers.add(params))
            .noise(images.add(Self::noise_field()))
            .rain(images.add(RainTable::empty()))
            .build()
    }

    /// Bake the original integer lattice once instead of hashing four corners
    /// per octave per pixel. Each mip wraps independently at its own cell count.
    fn noise_field() -> Image {
        const SIDE: u32 = 1024;
        const LEVELS: u32 = 6;
        let mut image = Image::new_uninit(
            Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            TextureFormat::R8Unorm,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.texture_descriptor.label = Some("cloud lattice");
        image.texture_descriptor.mip_level_count = LEVELS;
        image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            ..ImageSamplerDescriptor::linear()
        });
        // The levels hold 1024, 512, ... 32 cells across the same world period.
        // Downsampling would wash out the coarser silhouettes.
        let len = (0..LEVELS)
            .map(|level| (SIDE >> level).pow(2) as usize)
            .sum();
        let mut data = Vec::with_capacity(len);
        for level in 0..LEVELS {
            let side = SIDE >> level;
            for z in 0..side {
                let row =
                    z.wrapping_mul(3_812_015_801).wrapping_add(78_568_133);
                for x in 0..side {
                    let mut h = x.wrapping_mul(1_597_334_677).wrapping_add(row);
                    h = (h ^ (h >> 16)).wrapping_mul(2_246_822_519);
                    h = (h ^ (h >> 13)).wrapping_mul(3_266_489_917);
                    // Round the original 24-bit fraction to the nearest UNORM texel.
                    data.push((((h >> 8) * 255 + (1 << 23)) >> 24) as u8);
                }
            }
        }
        image.data = Some(data);
        image
    }
}

impl ForecastCache {
    // Reserve another 64 blocks for a delayed window after crossing the cell edge.
    const SLACK: f32 = 64.;
    const GUARD: f32 = WeatherKey::SIZE as f32 * 0.5 + Self::SLACK;
    const REACH: f32 = WeatherGrid::REACH as f32 - Self::SLACK;

    /// The observer samples the exact same forecast as the GPU, including zone overrides.
    pub fn grid(&self) -> Option<&WeatherGrid> {
        self.grid.as_deref()
    }

    /// Replace both endpoints together, including same-key corrections while paused.
    pub fn install(&mut self, grid: Option<Box<WeatherGrid>>) {
        self.peak = grid.as_ref().map_or(Vec2::ZERO, |grid| {
            grid.rows()
                .iter()
                .flatten()
                .flat_map(|cell| [cell.now, cell.next])
                .map(Weather::from)
                .fold(Vec2::ZERO, |peak, air| {
                    peak.max(Vec2::new(air.cloud, air.rain))
                })
        });
        self.grid = grid;
    }

    /// Align texel centers with forecast samples. The radial fade ends before the
    /// nearest valid sample boundary, with 64 blocks of slack for late server updates.
    fn parameters(&self, ticks: f64) -> [Vec4; 2] {
        let Some(grid) = self.grid() else {
            return [Vec4::ZERO; 2];
        };
        let size = WeatherKey::SIZE as f32;
        let side = WeatherGrid::SIDE as f32;
        let center = grid.key.midpoint().as_vec2();
        [
            Vec4::new(
                center.x,
                center.y,
                0.25 + 0.5 * grid.key.progress(ticks),
                1. / (size * side),
            ),
            Vec4::new(Self::GUARD, Self::REACH, self.peak.x, self.peak.y),
        ]
    }

    /// Keep wind in signed linear channels and coverage in Z/W, matching the
    /// camera's packed air vector so the shader can blend at the window edge.
    fn write_texture(
        &self,
        target: &Handle<Image>,
        images: &mut Assets<Image>,
    ) {
        let Some(grid) = self.grid() else { return };
        let Some(mut image) = images.get_mut(target) else {
            return;
        };
        for (z, row) in grid.rows().iter().enumerate() {
            for (x, cell) in row.iter().enumerate() {
                for (layer, code) in
                    [cell.now, cell.next].into_iter().enumerate()
                {
                    let air = Weather::from(code);
                    let color = Color::linear_rgba(
                        air.wind.x, air.wind.y, air.cloud, air.rain,
                    );
                    image
                        .set_color_at_3d(
                            x as u32,
                            z as u32,
                            layer as u32,
                            color,
                        )
                        .expect("each forecast cell owns two RGBA16F texels");
                }
            }
        }
    }
}

/// The two texture rows hold five fixed weights plus horizontal wind and
/// distance moments. Only interval clipping depends on fragment height/depth.
struct RainTable {
    directions: [Vec2; Self::AZIMUTHS],
    image: Image,
    previous: Option<(Vec2, f32, Weather)>,
}

impl Default for RainTable {
    /// Sample texel centers across a full turn so wrap filtering is continuous at zero.
    fn default() -> Self {
        Self {
            directions: std::array::from_fn(|i| {
                Vec2::from_angle(
                    std::f32::consts::TAU * (i as f32 + 0.5)
                        / Self::AZIMUTHS as f32,
                )
            }),
            image: Self::empty(),
            previous: None,
        }
    }
}

impl RainTable {
    // At full reach adjacent directions are about 55 blocks apart, well below a weather cell.
    const AZIMUTHS: usize = 256;
    const SAMPLES: usize = 5;
    const STRIDE: f32 = ForecastCache::REACH / Self::SAMPLES as f32;

    /// Allocate an initially dry table. It uses the cloud lattice's repeating linear sampler.
    fn empty() -> Image {
        Image::new_fill(
            Extent3d {
                width: Self::AZIMUTHS as u32,
                height: 2,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[0; 8],
            TextureFormat::Rgba16Float,
            RenderAssetUsages::all(),
        )
    }

    /// Match weather_at's radial fade and its delayed-window guard. Interpolate
    /// the weighted moments, so a dry neighbor cannot pull streaks toward the eye.
    fn bake(
        &mut self,
        grid: &WeatherGrid,
        eye: Vec2,
        ticks: f64,
        local: Weather,
    ) {
        let center = grid.key.midpoint().as_vec2();
        for (x, &direction) in self.directions.iter().enumerate() {
            let mut moments = Vec3::ZERO;
            let [a, b, c, d, last] = std::array::from_fn(|i| {
                let distance = (i as f32 + 0.5) * Self::STRIDE;
                let point = eye + direction * distance;
                let edge =
                    (point - center).abs().max_element() - ForecastCache::GUARD;
                let radius = distance.max(edge);
                if radius >= ForecastCache::REACH {
                    return 0.;
                }
                let t =
                    (radius * (4. / ForecastCache::REACH) - 3.).clamp(0., 1.);
                let fade = t * t * (3. - 2. * t);
                let air =
                    grid.sample(point.as_dvec2(), ticks).lerp(local, fade);
                let rain = (air.rain - local.rain).max(0.);
                let weight = rain * rain.sqrt();
                moments += air.wind.extend(distance) * weight;
                weight
            });
            for (y, values) in [Vec4::new(a, b, c, d), moments.extend(last)]
                .into_iter()
                .enumerate()
            {
                self.image
                    .set_color_at(
                        x as u32,
                        y as u32,
                        Color::LinearRgba(LinearRgba::from_vec4(values)),
                    )
                    .expect("two complete RGBA16F rain rows");
            }
        }
    }
}

/// Prepare the immutable forecast, frame coordinates and eye-relative rain
/// together so camera teleports and paused same-key corrections never lag a frame.
#[derive(SystemParam, TypedBuilder)]
pub(crate) struct WeatherUpload<'w, 's> {
    map: Res<'w, WeatherMap>,
    cache: Res<'w, ForecastCache>,
    sky: Res<'w, SkyFrame>,
    weather: Res<'w, WeatherFrame>,
    cameras: Query<
        'w,
        's,
        (&'static Camera, &'static super::CameraPose),
        With<CameraEnvironment>,
    >,
    images: ResMut<'w, Assets<Image>>,
    buffers: ResMut<'w, Assets<ShaderBuffer>>,
    layers: MessageWriter<'w, ImageLayer>,
    rain: Local<'s, RainTable>,
}

impl WeatherUpload<'_, '_> {
    /// Update the large-scale forecast only when replaced. A moving camera
    /// needs just a single small subresource write to the existing rain texture.
    pub(crate) fn follow(mut upload: WeatherUpload<'_, '_>) {
        let ticks = upload.sky.ticks();
        let changed = upload.cache.is_changed() || upload.map.is_changed();
        if changed {
            upload
                .cache
                .write_texture(&upload.map.image, &mut upload.images);
        }
        if changed || (upload.sky.is_changed() && upload.cache.grid.is_some()) {
            let params = upload.cache.parameters(ticks);
            if upload
                .buffers
                .get(&upload.map.params)
                .and_then(ShaderBuffer::cast_slice::<Vec4>)
                != Some(&params)
                && let Some(mut buffer) =
                    upload.buffers.get_mut(&upload.map.params)
            {
                buffer.clear();
                buffer.extend_from_slice(&params);
            }
        }
        let local = upload.weather.air;
        let Some(grid) = upload
            .cache
            .grid()
            .filter(|_| upload.cache.peak.y > local.rain)
        else {
            // A future wet window can have the same key and tick as a previous one.
            upload.rain.previous = None;
            return;
        };
        let Some((_, camera)) =
            upload.cameras.iter().find(|(c, _)| c.is_active)
        else {
            return;
        };
        let eye = camera.translation.xz();
        let stamp = (eye, grid.key.progress(ticks), local);
        if !changed && upload.rain.previous == Some(stamp) {
            return;
        }
        upload.rain.bake(grid, eye, ticks, local);
        upload.rain.previous = Some(stamp);
        let pixels = upload.rain.image.data.as_deref().expect("rain table");
        upload.layers.write(ImageLayer::replace(
            &mut upload.images,
            &upload.map.rain,
            0,
            pixels,
        ));
    }
}

/// Marks the camera-centred sky cloud entity, so a capture can move it to another
/// render layer when its measurements must exclude clouds.
#[derive(Component, Debug, Default, Clone, Copy)]
pub struct SkyClouds;

/// The same packed field is bound to the sky and all terrain passes. Keeping
/// the handle stable avoids rebuilding the material on every forecast update.
#[derive(Asset, AsBindGroup, TypePath, Debug, Clone, TypedBuilder)]
pub(crate) struct CloudLayer {
    #[storage(111, read_only)]
    sky: Handle<ShaderBuffer>,
    // Bind the same forecast as the fragments below the cloud bank.
    #[texture(121, dimension = "3d")]
    #[sampler(122)]
    weather: Handle<Image>,
    #[storage(123, read_only)]
    window: Handle<ShaderBuffer>,
    #[texture(124)]
    #[sampler(125)]
    noise: Handle<Image>,
    #[texture(130)]
    rain: Handle<Image>,
}

impl Material for CloudLayer {
    /// The lower sky face must pass the terrain depth test when viewed from above a bank.
    fn vertex_shader() -> ShaderRef {
        "shaders/clouds.wesl".into()
    }

    /// The entry point integrates the weather layer along each visible sky ray.
    fn fragment_shader() -> ShaderRef {
        // Both stages use the same cloud altitude and depth constants.
        Self::vertex_shader()
    }

    /// Blend over the atmospheric sky, with opaque terrain occluding the layer.
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }

    /// Draw behind water, rain and glass even when the mesh is camera-centered.
    fn depth_bias(&self) -> f32 {
        -2800.
    }

    /// Clouds never overwrite the terrain depth used by water and contact shadows.
    fn enable_prepass() -> bool {
        false
    }

    /// The projected weather field provides the cloud shadow, not the enclosing box.
    fn enable_shadows() -> bool {
        false
    }
}

impl CloudLayer {
    /// Camera-centered inward faces need no per-frame geometry or sky texture.
    pub(crate) fn spawn(
        mut commands: Commands<'_, '_>,
        mut meshes: ResMut<'_, Assets<Mesh>>,
        mut clouds: ResMut<'_, Assets<Self>>,
        sky: Res<'_, SkyLight>,
        map: Res<'_, WeatherMap>,
    ) {
        let inside = Mesh::from(Cuboid::from_size(Vec3::splat(
            2. * WeatherGrid::REACH as f32,
        )))
        .with_inverted_winding()
        .expect("triangulated sky box");
        commands.spawn((
            SkyClouds,
            Mesh3d(meshes.add(inside)),
            MeshMaterial3d(
                clouds.add(
                    Self::builder()
                        .sky(sky.0.clone())
                        .weather(map.image.clone())
                        .window(map.params.clone())
                        .noise(map.noise.clone())
                        .rain(map.rain.clone())
                        .build(),
                ),
            ),
            NoFrustumCulling,
            NotShadowCaster,
            Visibility::Hidden,
            DespawnOnExit(voxel_core::GameState::InGame),
        ));
    }

    /// Clear nights still show airglow. A submerged camera skips the sky pass.
    pub(crate) fn follow(
        weather: Res<'_, WeatherFrame>,
        cache: Option<Res<'_, ForecastCache>>,
        sky: Res<'_, SkyFrame>,
        cameras: Query<
            '_,
            '_,
            (&Camera, &super::CameraPose, &CameraEnvironment),
            Without<MeshMaterial3d<Self>>,
        >,
        mut clouds: Query<
            '_,
            '_,
            (&mut Transform, &mut Visibility),
            With<MeshMaterial3d<Self>>,
        >,
    ) {
        let camera = cameras.iter().find(|(c, _, _)| c.is_active);
        for (mut transform, mut visible) in &mut clouds {
            if let Some((_, eye, env)) = camera
                && !env.underwater
                // A distant shower remains visible from completely clear air.
                && (cache.as_ref().is_some_and(|c| c.peak.max_element() > 0.001) || weather.air.cloud > 0.001
                    || weather.flash > 0.
                    || sky.night() > 0.)
            {
                transform.translation = eye.translation;
                visible.set_if_neq(Visibility::Inherited);
            } else {
                visible.set_if_neq(Visibility::Hidden);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_core::{DayTime, WeatherCell, WeatherKind};

    /// Each octave wraps the same original hash lattice independently. Filtering
    /// a downsampled base would wash out coarse banks and their projected shadows.
    #[test]
    fn cloud_lattice_repeats_the_original_corners_at_every_scale() {
        let field = WeatherMap::noise_field();
        assert_eq!(field.texture_descriptor.format, TextureFormat::R8Unorm);
        assert_eq!(field.texture_descriptor.size.width, 1024);
        assert_eq!(field.texture_descriptor.mip_level_count, 6);
        assert!(matches!(
            field.sampler,
            ImageSampler::Descriptor(ImageSamplerDescriptor {
                address_mode_u: ImageAddressMode::Repeat,
                address_mode_v: ImageAddressMode::Repeat,
                ..
            })
        ));
        let mut bytes = field.data.as_deref().unwrap();
        for side in [1024, 512, 256, 128, 64, 32] {
            let (plane, rest) = bytes.split_at(side * side);
            // Original WESL hash at asymmetric X/Z corners, rounded to R8.
            assert_eq!(
                [plane[0], plane[1], plane[side], plane[31 * side + 31]],
                [59, 236, 165, 129]
            );
            bytes = rest;
        }
        assert!(bytes.is_empty());
    }

    /// The negative X/Z window maps each cell center and both times to the
    /// corresponding texel. Signed wind must survive the half-float upload.
    #[test]
    fn weather_texture_tracks_cell_centers_and_both_endpoints() {
        let mut images = Assets::<Image>::default();
        let mut buffers = Assets::<ShaderBuffer>::default();
        let map = WeatherMap::new(&mut images, &mut buffers);
        let mut cache = ForecastCache::default();
        let key = WeatherKey::at(IVec2::new(-513, -1), 300);
        let grid = WeatherGrid::gather(key, |p| {
            let wind = p.as_vec2() * 1.25;
            WeatherCell {
                now: Weather {
                    cloud: 0.77,
                    rain: 0.25,
                    wind,
                }
                .into(),
                next: Weather {
                    cloud: 0.05,
                    rain: 0.,
                    wind: -wind,
                }
                .into(),
                strike: None,
            }
        });
        cache.install(Some(Box::new(grid)));
        cache.write_texture(&map.image, &mut images);
        let field = images.get(&map.image).unwrap();
        let size = field.texture_descriptor.size;
        assert_eq!(size.width, WeatherGrid::SIDE as u32);
        assert_eq!(size.height, size.width);
        assert_eq!(size.depth_or_array_layers, 2);
        let grid = cache.grid().unwrap();
        let [coords, limits] = cache.parameters(key.start as f64);
        assert_eq!(coords.xy(), Vec2::new(-768., -256.));
        assert!(limits.y > crate::HorizonDistance::VeryLong.blocks() as f32);
        assert_eq!(limits.x + limits.y, (size.width - 1) as f32 * 256.);
        for x in 0..size.width {
            for y in 0..size.height {
                let uv = (UVec2::new(x, y).as_vec2() + 0.5) / size.width as f32;
                let point = coords.xy() + (uv - 0.5) / coords.w;
                for layer in 0..2 {
                    let time =
                        key.start + u64::from(layer) * WeatherKey::INTERVAL;
                    let air = grid.sample(point.as_dvec2(), time as f64);
                    let expected =
                        Vec4::new(air.wind.x, air.wind.y, air.cloud, air.rain);
                    let texel =
                        field.get_color_at_3d(x, y, layer).unwrap().to_linear();
                    assert!(
                        texel.to_vec4().abs_diff_eq(expected, 0.0005),
                        "{point} layer {layer}: {texel:?} vs {air:?}"
                    );
                }
            }
        }
    }

    /// Clock-only changes move the sample depth without rewriting the image.
    /// A same-key correction and a return to a preset must work with a frozen clock.
    #[test]
    fn weather_texture_writes_only_on_forecast_changes() {
        let mut world = World::new();
        let mut images = Assets::<Image>::default();
        let mut buffers = Assets::<ShaderBuffer>::default();
        let map = WeatherMap::new(&mut images, &mut buffers);
        let mut cache = ForecastCache::default();
        let key = WeatherKey::at(IVec2::ZERO, 300);
        cache.install(Some(Box::new(WeatherGrid::gather(key, |_| {
            WeatherCell::default()
        }))));
        let image = map.image.clone();
        let params = map.params.clone();
        world.insert_resource(images);
        world.insert_resource(buffers);
        world.insert_resource(map);
        world.insert_resource(cache);
        world.init_resource::<WeatherFrame>();
        world.init_resource::<Messages<ImageLayer>>();
        let mut schedule = Schedule::default();
        schedule.add_systems(WeatherUpload::follow);
        for (ticks, z) in [(290, 0.25), (375, 0.5), (510, 0.75)] {
            world.clear_trackers();
            world.insert_resource(SkyFrame::from(DayTime {
                ticks,
                advance: false,
            }));
            schedule.run(&mut world);
            let values = world
                .resource::<Assets<ShaderBuffer>>()
                .get(&params)
                .unwrap()
                .cast_slice::<Vec4>()
                .unwrap();
            assert_eq!(values[0].z, z);
            assert_eq!(
                world.is_resource_changed::<Assets<Image>>(),
                ticks == 290
            );
        }
        // Replacing the same key must refresh the GPU even when the clock stops.
        let storm = Weather::from(WeatherKind::Storm);
        world.resource_mut::<ForecastCache>().install(Some(Box::new(
            WeatherGrid::gather(key, |_| WeatherCell {
                now: storm.into(),
                next: storm.into(),
                strike: None,
            }),
        )));
        schedule.run(&mut world);
        let wet = world
            .resource::<Assets<Image>>()
            .get(&image)
            .unwrap()
            .get_color_at_3d(0, 0, 0)
            .unwrap()
            .to_linear();
        assert_eq!(wet.alpha, 1.);
        world.resource_mut::<ForecastCache>().install(None);
        schedule.run(&mut world);
        assert_eq!(
            world
                .resource::<Assets<ShaderBuffer>>()
                .get(&params)
                .unwrap()
                .cast_slice::<Vec4>()
                .unwrap(),
            &[Vec4::ZERO; 2]
        );
    }

    /// Compare both packed rows with the original fixed horizontal integrand.
    /// A dry interval or a clipped foreground must not move the weighted wind.
    #[test]
    fn rain_table_matches_horizontal_samples_and_unclipped_moments() {
        let key = WeatherKey::at(IVec2::new(-512, 97), 300);
        let grid = WeatherGrid::gather(key, |p| {
            let air = Weather {
                rain: ((p.x + 3 * p.y).rem_euclid(7) as f32) / 6.,
                cloud: 0.7,
                wind: p.as_vec2() * 2.,
            };
            WeatherCell {
                now: air.into(),
                next: Weather::from(WeatherKind::Storm).into(),
                strike: None,
            }
        });
        let ticks = 349.;
        let mut table = RainTable::default();
        // The second eye exercises the absolute guard of a late window.
        for eye in [Vec2::new(-511.5, 97.2), Vec2::new(-1813.5, 752.)] {
            let local = grid.sample(eye.as_dvec2(), ticks);
            table.bake(&grid, eye, ticks, local);
            for (x, &direction) in table.directions.iter().enumerate() {
                let row = |y| {
                    table
                        .image
                        .get_color_at(x as u32, y)
                        .unwrap()
                        .to_linear()
                        .to_vec4()
                };
                let [a, b, c, d] = row(0).to_array();
                let moments = row(1);
                let mut expected = Vec3::ZERO;
                for (i, weight) in
                    [a, b, c, d, moments.w].into_iter().enumerate()
                {
                    let distance = (i as f32 + 0.5) * RainTable::STRIDE;
                    let point = eye + direction * distance;
                    let radial = point.distance(eye);
                    let edge =
                        (point - key.midpoint().as_vec2()).abs().max_element()
                            - ForecastCache::GUARD;
                    let radius = radial.max(edge);
                    let fade_start = 0.75 * ForecastCache::REACH;
                    let t = ((radius - fade_start)
                        / (ForecastCache::REACH - fade_start))
                        .clamp(0., 1.);
                    let air = grid
                        .sample(point.as_dvec2(), ticks)
                        .lerp(local, t * t * (3. - 2. * t));
                    let density = (air.rain - local.rain).max(0.).powf(1.5);
                    assert!(
                        (weight - density).abs() < 0.0005,
                        "azimuth {x}, interval {i}"
                    );
                    expected += air.wind.extend(distance) * density;
                }
                let error = (moments.truncate() - expected).abs()
                    / expected.abs().max(Vec3::ONE);
                assert!(error.max_element() < 0.001, "{x}: {error}");
            }
        }
    }

    /// A paused correction or eye movement must replace just the rain rows, while
    /// an unchanged observer and repeated resource initialization do not rebuild them.
    #[test]
    fn rain_updates_follow_camera_and_reuse_renderer_assets() {
        let mut world = World::new();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<Assets<ShaderBuffer>>();
        world.init_resource::<WeatherMap>();
        world.init_resource::<WeatherFrame>();
        world.init_resource::<SkyFrame>();
        world.init_resource::<Messages<ImageLayer>>();
        let noise = world.resource::<WeatherMap>().noise.id();
        let rain = world.resource::<WeatherMap>().rain.id();
        let mut cache = ForecastCache::default();
        let key = WeatherKey::at(IVec2::ZERO, 0);
        let wet = |x| {
            Box::new(WeatherGrid::gather(key, |p| {
                let storm = Weather::from(WeatherKind::Storm);
                if p.x == x {
                    WeatherCell {
                        now: storm.into(),
                        next: storm.into(),
                        strike: None,
                    }
                } else {
                    WeatherCell::default()
                }
            }))
        };
        cache.install(Some(wet(1)));
        world.insert_resource(cache);
        let eye = world
            .spawn((Camera::default(), CameraEnvironment::default()))
            .id();
        let mut schedule = Schedule::default();
        schedule.add_systems(WeatherUpload::follow);
        let mut sample = |world: &mut World| {
            schedule.run(world);
            world
                .resource::<Assets<Image>>()
                .get(rain)
                .unwrap()
                .data
                .clone()
                .unwrap()
        };
        let first = sample(&mut world);
        assert_eq!(first.len(), RainTable::AZIMUTHS * 16);
        assert!(first.iter().any(|b| *b != 0));
        world.init_resource::<WeatherMap>();
        assert_eq!(world.resource::<WeatherMap>().noise.id(), noise);
        assert_eq!(world.resource::<WeatherMap>().rain.id(), rain);
        assert_eq!(first, sample(&mut world));
        assert_eq!(world.resource::<Messages<ImageLayer>>().len(), 1);
        world
            .get_mut::<super::super::CameraPose>(eye)
            .unwrap()
            .0
            .translation
            .x = 400.;
        let moved = sample(&mut world);
        assert_ne!(moved, first);
        world.resource_mut::<ForecastCache>().install(Some(wet(-1)));
        assert_ne!(sample(&mut world), moved);
        world.resource_mut::<ForecastCache>().install(None);
        sample(&mut world);
        assert_eq!(world.resource::<Messages<ImageLayer>>().len(), 3);
    }

    /// The CPU wrap length and the shader's tile must agree at every seam.
    #[test]
    fn cloud_period_matches_the_shader() {
        use wgsl_parse::syntax::{
            DeclarationKind, Expression, GlobalDeclaration, LiteralExpression,
        };

        // Read the named declaration, independent of layout, annotations
        // and comments. A reference to the name is not a declaration.
        let module = wgsl_parse::parse_str(include_str!("../weather_sky.wesl"))
            .expect("parse the shared cloud field");
        let period = module
            .global_declarations
            .iter()
            .find_map(|node| {
                let GlobalDeclaration::Declaration(decl) = node.node() else {
                    return None;
                };
                if decl.kind != DeclarationKind::Const
                    || *decl.ident.name() != "CLOUD_PERIOD"
                {
                    return None;
                }
                match decl.initializer.as_deref()? {
                    Expression::Literal(LiteralExpression::AbstractFloat(
                        v,
                    )) => Some(*v),
                    Expression::Literal(LiteralExpression::F32(v)) => {
                        Some(f64::from(*v))
                    },
                    Expression::Literal(LiteralExpression::AbstractInt(v)) => {
                        Some(*v as f64)
                    },
                    _ => None,
                }
            })
            .expect("CLOUD_PERIOD must be a numeric constant");
        assert_eq!(period.to_bits(), WeatherFrame::CLOUD_PERIOD.to_bits());
        let air = Weather {
            cloud: 1.,
            rain: 0.,
            wind: Vec2::new(-2., 4.),
        };
        let per_tick = voxel_core::solar_seconds(1.) * Weather::ADVECTION;
        let cycle = period / per_tick;
        let offset = WeatherFrame::cloud_drift(air, 0.25);
        assert!(
            offset.abs_diff_eq(
                WeatherFrame::cloud_drift(air, cycle + 0.25),
                1e-5
            )
        );
        assert!(offset.abs_diff_eq(Vec2::splat(0.04) - air.wind * 0.65, 1e-5));
        assert_eq!(
            WeatherFrame::cloud_drift(Weather::default(), cycle),
            Vec2::ZERO
        );
    }
}
