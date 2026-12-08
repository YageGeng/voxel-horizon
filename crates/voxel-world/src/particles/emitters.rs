//! Keeps GPU bursts pending until upload, then reuses a bounded number of empty native instances.
use std::{collections::HashMap, time::Duration};

use bevy::prelude::*;
use bevy::render::{
    MainWorld, mesh::RenderMesh, render_asset::RenderAssets, texture::GpuImage,
};
use bevy_hanabi::{
    EffectAsset, EffectMaterial, EffectMesh, EffectProperties,
    EffectSimulation, EffectSpawner, ParticleEffect,
};
use voxel_assets::GameState;

use super::{
    Debris,
    terrain::{TerrainBinding, TerrainMotion},
};

/// Native components held outside Hanabi until their mesh and all material slots can bind.
#[derive(Component)]
pub(super) struct PendingBurst {
    pub(super) instance: ParticleEffect,
    pub(super) mesh: EffectMesh,
    pub(super) material: EffectMaterial,
}

/// At most one idle emitter per asset keeps Hanabi's native particle slab warm.
#[derive(Resource, Default)]
pub(super) struct BurstPool {
    idle: HashMap<AssetId<EffectAsset>, (Entity, Duration)>,
    waiting: Vec<Entity>,
    next_seed: u32,
}

impl BurstPool {
    /// Retain up to three recently used effects, one for each common gameplay action.
    const MAX_IDLE: usize = 3;
    /// Ordinary follow-up actions can reuse their allocations; a quiet scene releases all slabs.
    const IDLE_TIME: Duration = Duration::from_secs(3);

    /// Takes an empty instance or creates one, with an independent seed and a fresh one-shot.
    pub(super) fn claim(
        &mut self,
        commands: &mut Commands<'_, '_>,
        effect: &Handle<EffectAsset>,
    ) -> (Entity, ParticleEffect) {
        let entity = if let Some((id, _)) = self.idle.remove(&effect.id())
            && commands.get_entity(id).is_ok()
        {
            id
        } else {
            commands.spawn(DespawnOnExit(GameState::InGame)).id()
        };
        self.waiting.push(entity);
        // An odd increment visits every u32 exactly once before wrapping. Hanabi hashes each seed.
        self.next_seed = self.next_seed.wrapping_add(0x9e37_79b9);
        let mut instance = ParticleEffect::new(effect.clone());
        instance.prng_seed = Some(self.next_seed);
        (entity, instance)
    }

    /// Installs native one-shots only after the previous renderer frame uploaded every bound asset.
    /// Hanabi's own tick then waits for its compute pipelines to be ready.
    pub(super) fn arm_uploaded(
        mut main: ResMut<'_, MainWorld>,
        meshes: Res<'_, RenderAssets<RenderMesh>>,
        images: Res<'_, RenderAssets<GpuImage>>,
        scene: super::scene::SceneReadiness<'_, '_>,
    ) {
        if main.resource::<Self>().waiting.is_empty() {
            return;
        }
        main.resource_scope(|world, mut pool: Mut<'_, Self>| {
            pool.waiting.retain(|&id| {
                let Ok(mut entity) = world.get_entity_mut(id) else {
                    return false;
                };
                let Some(burst) = entity.get::<PendingBurst>() else {
                    if scene.ready(
                        id,
                        entity.get::<bevy::render::sync_world::RenderEntity>(),
                        entity.get::<bevy_hanabi::CompiledParticleEffect>(),
                    ) && let Some(mut spawner) =
                        entity.get_mut::<EffectSpawner>()
                    {
                        spawner.active = true;
                        // The property payload can predate native extraction. Publish this action's
                        // page, origin and direction again before Hanabi consumes its one-shot.
                        if let Some(mut properties) =
                            entity.get_mut::<EffectProperties>()
                        {
                            properties.set_changed();
                        }
                        return false;
                    }
                    return true;
                };
                if meshes.get(burst.mesh.0.id()).is_none()
                    || !burst
                        .material
                        .images
                        .iter()
                        .all(|image| images.get(image.id()).is_some())
                {
                    return true;
                }
                if let Some(burst) = entity.take::<PendingBurst>() {
                    // Discard the completed CPU cycle on reuse while keeping the native slab entity.
                    entity.remove::<EffectSpawner>().insert((
                        burst.instance,
                        burst.mesh,
                        burst.material,
                        Visibility::Inherited,
                    ));
                }
                true
            });
        });
    }

    /// Releases terrain leases at the end of simulation and keeps only a small, short-lived GPU pool.
    pub(super) fn retire(
        time: Res<'_, Time<EffectSimulation>>,
        mut commands: Commands<'_, '_>,
        mut pool: ResMut<'_, Self>,
        mut active: Query<
            '_,
            '_,
            (Entity, &ParticleEffect, &EffectSpawner, &mut Debris),
            Without<PendingBurst>,
        >,
    ) {
        let now = time.elapsed();
        pool.idle.retain(|_, (id, until)| {
            if now < *until {
                return true;
            }
            commands.entity(*id).try_despawn();
            false
        });
        // Fragments age on the same bounded clock as their GPU simulation.
        let dt = time.delta_secs().min(TerrainMotion::MAX_STEP);
        for (id, effect, spawner, mut burst) in &mut active {
            if !spawner.has_completed() {
                continue;
            }
            burst.remaining -= dt;
            if burst.remaining > 0.0 {
                continue;
            }
            let mut entity = commands.entity(id);
            if pool.idle.len() < Self::MAX_IDLE
                && let std::collections::hash_map::Entry::Vacant(slot) =
                    pool.idle.entry(effect.handle.id())
            {
                slot.insert((id, now + Self::IDLE_TIME));
                entity
                    .remove::<(Debris, TerrainBinding)>()
                    .insert(Visibility::Hidden);
            } else {
                entity.despawn();
            }
        }
    }
}
