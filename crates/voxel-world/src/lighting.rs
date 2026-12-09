//! World-owned leases for chunk light fields used by items and GPU effects.
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use bevy::ecs::change_detection::Tick;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use voxel_assets::GameState;
use voxel_chunk::ChunkPos;
use voxel_mesh::{CellLights, LightLevels};

use crate::{ChunkMap, NeedsMesh};

/// Maintains the shared cell-light fields consumed by world objects and effects.
pub(crate) struct ChunkLightingPlugin;

impl Plugin for ChunkLightingPlugin {
    /// Resolves demand once every item and particle has submitted its occupied chunks.
    fn build(&self, app: &mut App) {
        app.init_resource::<LightDemand>().add_systems(
            PostUpdate,
            LightDemand::maintain.run_if(in_state(GameState::InGame)),
        );
    }
}

/// A pending request or the field from the most recent accepted mesh generation.
#[derive(Component, Default, Debug)]
pub(crate) struct ChunkIllumination(pub Option<CellLights>);

/// Reads the light of world cells from the shared fields, leasing the field of every chunk it
/// is asked about so the field stays computed while someone keeps reading it.
#[derive(SystemParam)]
pub(crate) struct LightReader<'w, 's> {
    map: Res<'w, ChunkMap>,
    fields: Query<'w, 's, Ref<'static, ChunkIllumination>>,
    demand: ResMut<'w, LightDemand>,
}

/// One cell's light, stamped with the cell, its chunk and the field's last change so callers
/// can skip unchanged samples.
pub(crate) struct LightSample {
    /// Sky and block light of the cell.
    pub(crate) levels: LightLevels,
    /// The sampled cell, the chunk entity holding it and when its field last changed.
    pub(crate) stamp: (IVec3, Entity, Tick),
}

impl LightReader<'_, '_> {
    /// The light of `cell`, or `None` while its chunk is unloaded or its field is not
    /// computed yet; either way the chunk's field is requested.
    pub(crate) fn sample(&mut self, cell: IVec3) -> Option<LightSample> {
        let (chunk, local) = ChunkPos::from_world(cell);
        let &id = self.map.0.get(&chunk)?;
        self.demand.extend([chunk]);
        let field = self.fields.get(id).ok()?;
        let lights = field.0.as_ref()?;
        Some(LightSample {
            levels: lights.at(local),
            stamp: (cell, id, field.last_changed()),
        })
    }
}

/// Producers submit occupied chunks; one shared lease outlives brief gaps between requests.
#[derive(Resource, Default)]
pub(crate) struct LightDemand {
    requested: HashSet<ChunkPos>,
    last_seen: HashMap<Entity, Duration>,
}

impl Extend<ChunkPos> for LightDemand {
    /// Combines overlapping requests before looking up chunks or scheduling remeshes.
    fn extend<I: IntoIterator<Item = ChunkPos>>(&mut self, chunks: I) {
        self.requested.extend(chunks);
    }
}

impl LightDemand {
    /// Requests missing fields and releases them after five seconds without any consumers.
    pub(crate) fn maintain(
        mut commands: Commands<'_, '_>,
        time: Res<'_, Time>,
        map: Res<'_, ChunkMap>,
        fields: Query<'_, '_, Entity, With<ChunkIllumination>>,
        mut demand: ResMut<'_, Self>,
    ) {
        let now = time.elapsed();
        let Self {
            requested,
            last_seen,
        } = &mut *demand;
        for pos in requested.drain() {
            if let Some(&id) = map.0.get(&pos) {
                last_seen.insert(id, now);
                if !fields.contains(id) {
                    commands
                        .entity(id)
                        .insert((ChunkIllumination::default(), NeedsMesh));
                }
            }
        }
        last_seen.retain(|_, seen| {
            now.saturating_sub(*seen) <= Duration::from_secs(5)
        });
        // Completed mesh jobs can return a field after its last lease expired.
        for id in &fields {
            if !last_seen.contains_key(&id) {
                commands.entity(id).remove::<ChunkIllumination>();
            }
        }
    }
}
