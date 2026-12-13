//! World-wide chunk bookkeeping resources.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use voxel_chunk::{Biome, BiomeChanges, BiomeTile, Chunk, ChunkPos};

/// Map of active and in-flight entities. All structural writes update the
/// corresponding column mask, including restores and externally supplied terrain.
#[derive(Clone, Debug, Default, Resource)]
pub struct ChunkMap(pub ChunkIndex);

/// One bit per vertical layer. A column fits into a single integer, so a
/// teleport never needs to walk the entire resident entity table.
#[derive(Clone, Debug, Default)]
pub struct ChunkIndex {
    entities: HashMap<ChunkPos, Entity>,
    columns: HashMap<IVec2, ColumnState>,
    biome_changes: BiomeChanges,
}

/// Lifecycle and shared metadata are released together with the final vertical layer.
#[derive(Clone, Debug, Default)]
struct ColumnState {
    layers: u128,
    pending: u128,
    biomes: Option<Arc<BiomeTile>>,
}

impl ChunkIndex {
    pub(crate) const ALL: u128 =
        u128::MAX >> (128 - voxel_chunk::SkyScan::LAYERS);

    /// Record the entity before its task starts to prevent a second dispatch of this layer.
    pub fn insert(&mut self, pos: ChunkPos, entity: Entity) -> Option<Entity> {
        let old = self.entities.insert(pos, entity);
        if old.is_none() && pos.layer_bit() != 0 {
            self.columns.entry(pos.0.xz()).or_default().layers |=
                pos.layer_bit();
        }
        old
    }

    /// Reserve a layer without making an unfinished worker result available to subscribers.
    pub(crate) fn reserve(&mut self, pos: ChunkPos, entity: Entity) {
        self.insert(pos, entity);
        self.columns.entry(pos.0.xz()).or_default().pending |= pos.layer_bit();
    }

    /// Clear a reservation on either publication or cancellation.
    pub(crate) fn finish(&mut self, pos: ChunkPos) {
        if let Some(stack) = self.columns.get_mut(&pos.0.xz()) {
            stack.pending &= !pos.layer_bit();
        }
    }

    /// Whole-stack captures need no individual lookups until all worker slots are complete.
    #[must_use]
    pub fn ready(&self, key: IVec2) -> bool {
        self.columns
            .get(&key)
            .is_some_and(|s| s.layers == Self::ALL && s.pending == 0)
    }

    /// Install metadata only on a live stack. Late worker results cannot revive departed keys.
    pub fn set_biomes(&mut self, key: IVec2, tile: Arc<BiomeTile>) {
        if let Some(stack) = self.columns.get_mut(&key)
            && stack.biomes.is_none()
        {
            stack.biomes = Some(tile);
            self.biome_changes.record(key);
        }
    }

    /// Read the authoritative tile without generating any terrain.
    pub fn biomes(&self, key: IVec2) -> Option<&Arc<BiomeTile>> {
        self.columns.get(&key)?.biomes.as_ref()
    }

    /// Resolve the exact player cell, including negative chunk boundaries.
    pub fn biome(&self, x: i32, z: i32) -> Option<Biome> {
        self.biomes(IVec2::new(
            x.div_euclid(Chunk::SIZE),
            z.div_euclid(Chunk::SIZE),
        ))
        .map(|tile| tile.at(x, z))
    }

    /// A stationary view only needs repainting when a tile was published or evicted.
    pub fn biome_changes(&self) -> &BiomeChanges {
        &self.biome_changes
    }

    /// Remove the last bit together with the column so travel cannot grow the index forever.
    pub fn remove(&mut self, pos: &ChunkPos) -> Option<Entity> {
        let old = self.entities.remove(pos)?;
        let key = pos.0.xz();
        if let Some(stack) = self.columns.get_mut(&key) {
            let keep = !pos.layer_bit();
            stack.layers &= keep;
            stack.pending &= keep;
            if stack.layers == 0 {
                if stack.biomes.is_some() {
                    self.biome_changes.record(key);
                }
                self.columns.remove(&key);
            }
        }
        Some(old)
    }

    /// Return all present layers, including work whose result has not arrived yet.
    pub(crate) fn layers(&self, key: IVec2) -> u128 {
        self.columns.get(&key).map_or(0, |s| s.layers)
    }

    /// Count resident layers without probing the entity table for every possible height.
    #[must_use]
    pub fn column_len(&self, key: IVec2) -> usize {
        self.layers(key).count_ones() as usize
    }

    /// Iterate the occupied heights of a column without borrowing the live index during removal.
    pub fn column(&self, key: IVec2) -> impl Iterator<Item = ChunkPos> + use<> {
        Self::positions(key, self.layers(key))
    }

    /// Expand only set bits, from the bottom of the column upwards.
    fn positions(key: IVec2, mut mask: u128) -> impl Iterator<Item = ChunkPos> {
        std::iter::from_fn(move || {
            if mask == 0 {
                return None;
            }
            let y = ChunkPos::MIN_Y + mask.trailing_zeros() as i32;
            mask &= mask - 1;
            Some(ChunkPos(IVec3::new(key.x, y, key.y)))
        })
    }

    /// Merge overlapping 3×3×3 mesh neighborhoods before looking up individual live entities.
    pub(crate) fn affected(
        &self,
        changes: impl Iterator<Item = ChunkPos>,
    ) -> impl Iterator<Item = Entity> + '_ {
        let mut affected = HashMap::<IVec2, u128>::new();
        for pos in changes {
            let bit = pos.layer_bit();
            // A vertical neighbor may sample this layer even at a diagonal column edge.
            let mask = bit | (bit << 1) | (bit >> 1);
            for dx in -1..=1 {
                for dz in -1..=1 {
                    *affected
                        .entry(pos.0.xz() + IVec2::new(dx, dz))
                        .or_default() |= mask;
                }
            }
        }
        affected
            .into_iter()
            .flat_map(|(key, mask)| {
                Self::positions(key, self.layers(key) & mask)
            })
            .filter_map(|pos| self.entities.get(&pos).copied())
    }

    /// Iterate occupied horizontal keys only, without visiting all 116 layers.
    pub(crate) fn columns(&self) -> impl Iterator<Item = IVec2> + '_ {
        self.columns.keys().copied()
    }

    /// Take ownership of all entities on world exit, discarding the acceleration index.
    pub(crate) fn into_values(self) -> impl Iterator<Item = Entity> {
        self.entities.into_values()
    }
}

impl std::ops::Deref for ChunkIndex {
    type Target = HashMap<ChunkPos, Entity>;
    /// Preserve read-only lookups without exposing mutations that bypass the column masks.
    fn deref(&self) -> &Self::Target {
        &self.entities
    }
}

impl<'a> IntoIterator for &'a ChunkIndex {
    type Item = (&'a ChunkPos, &'a Entity);
    type IntoIter = std::collections::hash_map::Iter<'a, ChunkPos, Entity>;
    /// Iterate the live index without exposing mutable entries.
    fn into_iter(self) -> Self::IntoIter {
        self.entities.iter()
    }
}

impl FromIterator<(ChunkPos, Entity)> for ChunkIndex {
    /// Seed both lookups when a caller supplies an already populated world.
    fn from_iter<I: IntoIterator<Item = (ChunkPos, Entity)>>(iter: I) -> Self {
        let mut index = Self::default();
        for (pos, entity) in iter {
            index.insert(pos, entity);
        }
        index
    }
}

/// Data of edited chunks that are currently unloaded; while a world is saved, unloaded
/// chunks whose data has not reached the disk yet.
#[derive(Clone, Debug, Default, Resource)]
pub struct EditedChunks(pub HashMap<ChunkPos, Arc<Chunk>>);

/// Stand-in neighbour for chunks below the world: a fully occluding
/// uniform chunk, so the underside of the world is never meshed.
#[derive(Clone, Debug, Resource)]
pub struct WorldFloor(pub Arc<Chunk>);
