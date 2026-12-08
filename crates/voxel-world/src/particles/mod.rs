//! World-space GPU effects for mining and knapping.
mod burst;
mod effect;
mod emitters;
mod scene;
mod surface;
pub(crate) mod terrain;

use std::collections::HashMap;

use bevy::core_pipeline::core_3d::{AlphaMask3d, Opaque3d};
use bevy::ecs::system::SystemParam;
use bevy::light::Atmosphere;
use bevy::prelude::*;
use bevy::render::{
    ExtractSchedule, Render, RenderApp, RenderSystems,
    render_phase::{BinnedPhaseItem, ViewBinnedRenderPhases},
    sync_world::MainEntity,
};
use bevy_hanabi::EffectSystems;
use bevy_hanabi::prelude::{
    EffectAsset, EffectMaterial, EffectMesh, EffectProperties, HanabiPlugin,
};
use voxel_assets::{BlockTextures, Blocks, GameState};
use voxel_block::{BlockId, Face, Layer};
use voxel_render::{BiomeMap, DayTime};

use self::burst::Burst;
use self::effect::Scatter;
use self::emitters::{BurstPool, PendingBurst};
use self::surface::{DebrisSurfaces, SurfaceModifier};
use self::terrain::{ParticleTerrain, ParticleTerrainPlugin};
use crate::StreamingSet;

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
    /// A knapped cell sheds a few tiny flakes of `state` from `point`, thrown toward `away`.
    Chips {
        /// What the flakes are made of.
        state: BlockId,
        /// Where the cell was.
        point: Vec3,
        /// Unit direction the flakes fly off in, away from the knapper's eyes.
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
pub(crate) struct WorldParticlePlugin;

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
            .add_systems(ExtractSchedule, BurstPool::arm_uploaded)
            .add_systems(
                Render,
                (
                    Self::remove_stale_draws::<Opaque3d>,
                    Self::remove_stale_draws::<AlphaMask3d>,
                )
                    .in_set(RenderSystems::Queue)
                    .before(EffectSystems::QueueEffects),
            );
        app.add_plugins((ParticleTerrainPlugin, scene::ParticleScenePlugin))
            .init_resource::<FragmentEffects>()
            .init_resource::<BurstPool>()
            .init_resource::<DebrisSurfaces>()
            .init_resource::<FragmentSun>()
            .add_systems(
                PreUpdate,
                FragmentSun::sample.run_if(in_state(GameState::InGame)),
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
                    Debris::light
                        .run_if(resource_changed::<FragmentSun>)
                        .run_if(any_with_component::<Debris>),
                )
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(OnExit(GameState::InGame), FragmentEffects::clear);
    }
}

impl WorldParticlePlugin {
    /// Hanabi 0.20 creates temporary draw entities every frame. Bevy retains opaque and
    /// masked bins, so evict departed draw entities before Hanabi queues their replacements.
    fn remove_stale_draws<P: BinnedPhaseItem>(
        mut views: ResMut<'_, ViewBinnedRenderPhases<P>>,
        entities: Query<'_, '_, Entity>,
        mut stale: Local<'_, Vec<MainEntity>>,
    ) {
        for phase in views.0.values_mut() {
            for bin in phase.non_mesh_items.values() {
                stale.extend(bin.entities.iter().filter_map(
                    |(main, render)| {
                        (!entities.contains(*render)).then_some(*main)
                    },
                ));
            }
            for main in stale.drain(..) {
                phase.remove(main);
            }
        }
    }
}

/// Scene sunlight shared by all emitters, including clients with no atmosphere.
#[derive(Resource)]
struct FragmentSun {
    clock: Option<DayTime>,
    value: Vec4,
}

impl Default for FragmentSun {
    /// A camera without an atmosphere uses the neutral daylight material.
    fn default() -> Self {
        Self {
            clock: None,
            value: SurfaceModifier::sunlight(None),
        }
    }
}

impl FragmentSun {
    /// Recomputes the sky only when its clock or the presence of an atmosphere changes.
    fn sample(
        day: Option<Res<'_, DayTime>>,
        atmospheres: Query<'_, '_, (), With<Atmosphere>>,
        mut sun: ResMut<'_, Self>,
    ) {
        let clock = day.as_deref().copied().filter(|_| !atmospheres.is_empty());
        if sun.clock != clock {
            sun.clock = clock;
            sun.value = SurfaceModifier::sunlight(clock.as_ref());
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
    sun: Res<'w, FragmentSun>,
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
            properties.set("sunlight", renderer.sun.value.into());
            let [terrain, shapes] = binding.textures();
            let images = vec![
                terrain,
                shapes,
                renderer.textures.array.clone(),
                surface,
                renderer.biome.image.clone(),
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
        sun: Res<'_, FragmentSun>,
        mut emitters: Query<'_, '_, &mut EffectProperties, With<Self>>,
    ) {
        let sunlight = sun.value.into();
        for properties in &mut emitters {
            EffectProperties::set_if_changed(properties, "sunlight", sunlight);
        }
    }
}
