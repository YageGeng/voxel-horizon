//! World-space GPU effects for voxel mining and waterfall landings.
mod burst;
mod effect;
mod emitters;
mod scene;
mod spray;
mod surface;
mod terrain;

use std::collections::HashMap;

use bevy::ecs::system::SystemParam;
use bevy::light::Atmosphere;
use bevy::prelude::*;
use bevy::render::{ExtractSchedule, RenderApp};
use bevy_hanabi::prelude::{
    EffectAsset, EffectMaterial, EffectMesh, EffectProperties, HanabiPlugin,
};
use voxel_assets::{BlockTextures, Blocks};
use voxel_block::{BlockId, Face, Layer};
use voxel_core::GameState;
use voxel_render::{
    BiomeMap, DayTimeVisuals, RenderSet, ShaderOptions, SkyFrame,
};
use voxel_world::StreamingSet;

use self::burst::Burst;
use self::effect::Scatter;
use self::emitters::{BurstPool, PendingBurst};
use self::surface::{DebrisSurfaces, SurfaceModifier};
use self::terrain::{ParticleTerrain, ParticleTerrainPlugin};

/// What mining did to a block, so the world can throw matching fragments.
#[derive(Clone, Copy, Debug, Event)]
pub enum MiningDebris {
    /// A struck face sheds a few chips while the block holds.
    Hit {
        /// State being mined.
        state: BlockId,
        /// Where the player's ray meets the block.
        point: Vec3,
        /// Face the player is striking.
        face: Face,
    },
    /// A hard surface sheds fine fragments alongside the larger impact particles.
    Chips {
        /// What the flakes are made of.
        state: BlockId,
        /// Where the tool touched the rock.
        point: Vec3,
        /// Unit direction pointing away from the exposed face.
        away: Vec3,
    },
    /// A removed block bursts into fragments filling its cell.
    Break {
        /// State that was removed.
        state: BlockId,
        /// Its cell, now empty.
        cell: IVec3,
    },
}

/// Marks an active Hanabi fragment emitter. Individual fragments live on the GPU.
#[derive(Component, Debug, Clone, Copy)]
#[require(scene::FragmentInstance)]
pub struct Debris {
    /// Maximum remaining particle lifetime, counted after the upload-gated spawner fires.
    remaining: f32,
}

/// Pending gameplay requests and shared GPU effect descriptions for the current pack.
#[derive(Resource, Default)]
struct FragmentEffects {
    requests: Vec<MiningDebris>,
    assets: HashMap<(Scatter, Layer, usize), Handle<EffectAsset>>,
}

/// Registers the fragment renderer only in apps with a Bevy render world.
pub struct WorldParticlePlugin;

impl Plugin for WorldParticlePlugin {
    /// Headless gameplay still emits mining events, without allocating visual entities.
    fn build(&self, app: &mut App) {
        if app.get_sub_app(RenderApp).is_none() {
            return;
        }
        if !app.is_plugin_added::<HanabiPlugin>() {
            app.add_plugins(HanabiPlugin);
        }
        app.sub_app_mut(RenderApp)
            .add_systems(ExtractSchedule, BurstPool::arm_uploaded);
        app.add_plugins((ParticleTerrainPlugin, scene::ParticleScenePlugin))
            .init_resource::<FragmentEffects>()
            .init_resource::<BurstPool>()
            .init_resource::<DebrisSurfaces>()
            .add_systems(
                PostUpdate,
                // Include newly spawned bursts and use this frame's projected sun.
                Debris::light
                    .after(RenderSet::Sky)
                    .before(
                        bevy_hanabi::EffectSystems::UpdatePropertiesFromAsset,
                    )
                    .run_if(in_state(GameState::InGame))
                    .run_if(any_with_component::<Debris>),
            )
            .add_observer(FragmentEffects::queue)
            .add_systems(
                Update,
                (
                    FragmentEffects::emit
                        .after(StreamingSet::Apply)
                        .run_if(resource_exists::<Blocks>)
                        .run_if(resource_exists::<BlockTextures>)
                        .run_if(resource_exists::<BiomeMap>),
                    BurstPool::retire.before(FragmentEffects::emit),
                    // Mesh swaps publish and retire the sparse landing lists
                    // before this frame's distance budget selects emitters.
                    spray::SprayBudget::update
                        .after(StreamingSet::Apply)
                        .run_if(
                            any_with_component::<voxel_scene::WaterImpacts>
                                .or_else(any_with_component::<spray::Spray>),
                        ),
                )
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                OnEnter(GameState::InGame),
                FragmentEffects::prepare
                    .run_if(resource_exists::<Blocks>)
                    .run_if(resource_exists::<BlockTextures>),
            )
            .add_systems(OnExit(GameState::InGame), FragmentEffects::clear);
    }
}

/// Read the frame once per batch of active emitters, with neutral light in standalone scenes.
#[derive(SystemParam)]
struct FragmentSun<'w, 's> {
    sky: Option<Res<'w, SkyFrame>>,
    options: Option<Res<'w, ShaderOptions>>,
    atmospheres: Query<'w, 's, (), With<Atmosphere>>,
}

impl FragmentSun<'_, '_> {
    /// Spray uses diffuse sky light. Keep the non-HDR classic droplets in
    /// the range of its light map instead of the brighter daytime PBR whites.
    fn spray_light(&self) -> Vec3 {
        const CLASSIC_SPRAY_EXPOSURE: f32 = 0.46;
        if self.options.as_ref().is_some_and(|options| options.classic) {
            return Vec3::splat(
                CLASSIC_SPRAY_EXPOSURE
                    * self.sky.as_deref().map_or(1., |sky| sky.sky_factor()),
            );
        }
        self.sky.as_deref().map_or(Vec3::ONE, |sun| {
            Vec3::ONE.lerp(SkyFrame::NIGHT_SKY, sun.night())
        })
    }

    /// Classic rendering needs only the sky factor, even without an atmosphere.
    fn value(&self) -> Vec4 {
        let sky = self.sky.as_deref();
        if self.options.as_ref().is_some_and(|options| options.classic) {
            SurfaceModifier::classic_sunlight(sky)
        } else {
            SurfaceModifier::sunlight(
                sky.filter(|_| !self.atmospheres.is_empty()),
            )
        }
    }
}

/// Resources needed to turn gameplay events into textured, terrain-aware GPU bursts.
#[derive(SystemParam)]
struct FragmentRenderer<'w, 's> {
    commands: Commands<'w, 's>,
    terrain: ResMut<'w, ParticleTerrain>,
    pool: ResMut<'w, BurstPool>,
    surfaces: ResMut<'w, DebrisSurfaces>,
    blocks: Res<'w, Blocks>,
    textures: Res<'w, BlockTextures>,
    biome: Res<'w, BiomeMap>,
    images: ResMut<'w, Assets<Image>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    effects: ResMut<'w, Assets<EffectAsset>>,
}

impl FragmentEffects {
    /// Preserves each action and its exact hit point until the render assets are available.
    fn queue(
        event: On<'_, '_, MiningDebris>,
        state: Res<'_, State<GameState>>,
        mut effects: ResMut<'_, Self>,
    ) {
        if *state.get() == GameState::InGame {
            effects.requests.push(*event);
        }
    }

    /// Emits one independent Hanabi instance per action and shares immutable effect assets.
    fn emit(
        mut effects: ResMut<'_, Self>,
        mut renderer: FragmentRenderer<'_, '_>,
    ) {
        let Self { requests, assets } = &mut *effects;
        for request in requests.drain(..) {
            let burst = Burst::new(request, &renderer.blocks.0);
            let Some((mesh, surface)) = renderer.surfaces.get(
                burst.state,
                &renderer.blocks,
                &renderer.textures,
                &mut renderer.images,
                &mut renderer.meshes,
            ) else {
                continue;
            };
            let binding = renderer.terrain.bind(
                &burst,
                &renderer.blocks.0,
                &mut renderer.images,
            );
            let layer = renderer.blocks.0.state(burst.state).layer;
            let effect = assets
                .entry((burst.kind, layer, binding.bank()))
                .or_insert_with(|| {
                    renderer
                        .effects
                        .add(burst.kind.effect(layer, binding.bank()))
                });
            let mut properties = EffectProperties::default();
            properties.set("direction", burst.direction.into());
            properties.set("extent", burst.extent.into());
            properties.set("terrain_origin", binding.origin().into());
            properties.set("terrain_page", binding.page().into());
            // Debris::light sets sunlight after all emitters and the sky are ready.
            let [terrain, shapes] = binding.textures();
            let images = vec![
                terrain,
                shapes,
                renderer.textures.array.clone(),
                surface,
                // Keep Hanabi slots in lockstep with the biome ID and swatch bindings.
                renderer.biome.image.clone(),
                renderer.biome.palette.clone(),
            ];
            let (entity, instance) =
                renderer.pool.claim(&mut renderer.commands, effect);
            renderer.commands.entity(entity).insert((
                Debris {
                    remaining: burst.kind.lifetime().1,
                },
                PendingBurst {
                    instance,
                    material: EffectMaterial { images },
                    mesh: EffectMesh(mesh),
                },
                properties,
                binding,
                Transform::from_translation(burst.origin.as_vec3()),
            ));
        }
    }

    /// Bakes the pack's surface and collision tables on entering a world, so the first hit
    /// does not stall on them.
    fn prepare(
        blocks: Res<'_, Blocks>,
        textures: Res<'_, BlockTextures>,
        mut surfaces: ResMut<'_, DebrisSurfaces>,
        mut terrain: ResMut<'_, ParticleTerrain>,
        mut images: ResMut<'_, Assets<Image>>,
    ) {
        surfaces.prepare(&blocks, &textures, &mut images);
        terrain.prepare(&blocks.0, &mut images);
    }

    /// Drops queued events, meshes and effect handles belonging to the outgoing pack.
    fn clear(
        mut effects: ResMut<'_, Self>,
        mut surfaces: ResMut<'_, DebrisSurfaces>,
        mut pool: ResMut<'_, BurstPool>,
    ) {
        *pool = BurstPool::default();
        *effects = Self::default();
        *surfaces = DebrisSurfaces::default();
    }
}

impl Debris {
    /// Propagates sky changes, including abrupt time-of-day edits, to living bursts.
    fn light(
        sun: FragmentSun<'_, '_>,
        mut emitters: Query<'_, '_, &mut EffectProperties, With<Self>>,
    ) {
        let sunlight = sun.value().into();
        for properties in &mut emitters {
            EffectProperties::set_if_changed(properties, "sunlight", sunlight);
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;
    use voxel_core::DayTime;
    use voxel_render::{DayTimeVisuals, ShaderProfile};

    use super::*;

    /// While shaders are off the sun sample marks classic rendering, with no sun direction
    /// and the classic sky factor; with shaders on it is the sun again.
    #[test]
    fn fragment_sun_marks_classic_mode() {
        let mut world = World::new();
        let night = DayTime {
            ticks: 0,
            advance: false,
        };
        let sky = SkyFrame::from(night);
        world.insert_resource(sky);
        world.insert_resource(ShaderOptions::classic());
        world.spawn(Atmosphere::earth(Handle::default()));
        let sample = |world: &mut World| {
            world
                .run_system_once(|sun: FragmentSun<'_, '_>| sun.value())
                .unwrap()
        };
        assert_eq!(
            sample(&mut world),
            Vec4::new(0., 0., 0., night.sky_factor())
        );
        world.insert_resource(ShaderProfile::Low.options());
        assert_eq!(sample(&mut world), SurfaceModifier::sunlight(Some(&sky)));
    }
}
