//! Chunk membership of active ground stacks and spills awaiting command playback.
use bevy::ecs::{
    change_detection::Tick,
    entity::{EntityHashMap, EntityHashSet},
    lifecycle::HookContext,
    world::DeferredWorld,
};
use bevy::platform::collections::{HashMap, hash_map::Entry};
use bevy::prelude::*;
use voxel_chunk::ChunkPos;

use super::DroppedItem;

/// Eight-block bins subdivide each chunk without mixing membership across chunk boundaries.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct DropBin(IVec3);

impl DropBin {
    const EDGE: i32 = 8;

    /// Returns the enclosing chunk, including on the negative side of the origin.
    fn chunk(self) -> ChunkPos {
        ChunkPos(
            self.0.div_euclid(IVec3::splat(
                voxel_chunk::Chunk::SIZE / Self::EDGE,
            )),
        )
    }

    /// Visits every bin whose centers could touch the expanded edit bounds.
    pub(crate) fn covering(min: Vec3, max: Vec3) -> impl Iterator<Item = Self> {
        let lo = Self::from(min).0;
        let hi = Self::from(max).0;
        (lo.y..=hi.y).flat_map(move |y| {
            (lo.z..=hi.z).flat_map(move |z| {
                (lo.x..=hi.x).map(move |x| Self(IVec3::new(x, y, z)))
            })
        })
    }
}

impl From<Vec3> for DropBin {
    /// Uses the same floor convention as voxel coordinates.
    fn from(center: Vec3) -> Self {
        Self(
            center
                .floor()
                .as_ivec3()
                .div_euclid(IVec3::splat(Self::EDGE)),
        )
    }
}

/// The reverse map records the last published bin, even when a public ECS write replaced the stack.
#[derive(Resource, typed_builder::TypedBuilder)]
pub(crate) struct DropIndex {
    #[builder(default)]
    chunks: HashMap<ChunkPos, HashMap<DropBin, EntityHashSet>>,
    #[builder(default)]
    locations: EntityHashMap<DropBin>,
    #[builder(default)]
    pending: EntityHashMap<DroppedItem>,
    last_sync: Tick,
}

impl FromWorld for DropIndex {
    /// Backfills stacks when a standalone editor or simulation plugin first constructs the index.
    fn from_world(world: &mut World) -> Self {
        let mut index = Self::builder().last_sync(world.change_tick()).build();
        for (id, item) in world.query::<(Entity, &DroppedItem)>().iter(world) {
            index.track(id, item.position());
        }
        index
    }
}

impl DropIndex {
    /// Includes direct ECS spawns, replacements and items restored by streaming.
    pub(super) fn inserted(mut world: DeferredWorld<'_>, ctx: HookContext) {
        let center = world
            .get::<DroppedItem>(ctx.entity)
            .expect("insert hook has the stack")
            .position();
        if let Some(mut index) = world.get_resource_mut::<Self>() {
            index.track(ctx.entity, center);
        }
    }

    /// Removes the recorded location even if the old component was overwritten in place.
    pub(super) fn discarded(mut world: DeferredWorld<'_>, ctx: HookContext) {
        if let Some(mut index) = world.get_resource_mut::<Self>()
            && let Some(bin) = index.locations.remove(&ctx.entity)
        {
            index.remove(bin, ctx.entity);
        }
    }

    /// Releases empty bins and chunks after the last stack leaves.
    fn remove(&mut self, bin: DropBin, id: Entity) {
        let chunk = bin.chunk();
        if let Some(bins) = self.chunks.get_mut(&chunk) {
            if let Some(items) = bins.get_mut(&bin) {
                items.remove(&id);
                if items.is_empty() {
                    bins.remove(&bin);
                }
            }
            if bins.is_empty() {
                self.chunks.remove(&chunk);
            }
        }
    }

    /// Publishes a center from any writer, comparing against actual recorded membership.
    pub(crate) fn track(&mut self, id: Entity, center: Vec3) {
        let bin = DropBin::from(center);
        match self.locations.entry(id) {
            Entry::Occupied(mut entry) => {
                if *entry.get() == bin {
                    return;
                }
                let old = entry.insert(bin);
                self.remove(old, id);
            }
            Entry::Vacant(entry) => {
                entry.insert(bin);
            }
        }
        self.chunks
            .entry(bin.chunk())
            .or_default()
            .entry(bin)
            .or_default()
            .insert(id);
    }

    /// Reconciles unannounced mutable writes since the last snapshot taken by any world editor.
    pub(crate) fn synchronize(
        &mut self,
        active: &mut Query<'_, '_, (Entity, &mut DroppedItem)>,
        now: Tick,
    ) {
        let last = self.last_sync;
        let expired = now.get().wrapping_sub(last.get()) >= Tick::MAX.get();
        active.iter_mut().for_each(|(id, item)| {
            // ParamSet can release and reacquire the editor around a write in the very same tick.
            if expired
                || item.last_changed() == last
                || item.is_changed_after(last)
            {
                self.track(id, item.position());
            }
        });
        self.last_sync = now;
    }

    /// Skips the broad phase when no active or deferred stacks exist.
    pub(crate) fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Yields only centers in one edit bin.
    pub(crate) fn in_bin(
        &self,
        bin: DropBin,
    ) -> impl Iterator<Item = Entity> + '_ {
        self.chunks
            .get(&bin.chunk())
            .and_then(|bins| bins.get(&bin))
            .into_iter()
            .flatten()
            .copied()
    }

    /// Yields only centers owned by this streaming chunk.
    pub(super) fn in_chunk(
        &self,
        chunk: ChunkPos,
    ) -> impl Iterator<Item = Entity> + '_ {
        self.chunks
            .get(&chunk)
            .into_iter()
            .flat_map(|bins| bins.values())
            .flatten()
            .copied()
    }

    /// A stack can touch an arriving chunk from its own bins or the first bin across any border.
    pub(super) fn near_chunk(
        &self,
        chunk: ChunkPos,
    ) -> impl Iterator<Item = DropBin> + '_ {
        let width = voxel_chunk::Chunk::SIZE / DropBin::EDGE;
        let origin = chunk.0 * width;
        let lo = origin - IVec3::ONE;
        let hi = origin + IVec3::splat(width);
        std::iter::once(chunk)
            .chain(chunk.neighbors().map(|(_, pos)| pos))
            .filter_map(|owner| self.chunks.get(&owner))
            .flat_map(|bins| bins.keys().copied())
            .filter(move |bin| bin.0.cmpge(lo).all() && bin.0.cmple(hi).all())
    }

    /// Enumerates occupied chunks for removals that did not carry a chunk coordinate.
    pub(super) fn occupied_chunks(
        &self,
    ) -> impl Iterator<Item = ChunkPos> + '_ {
        self.chunks.keys().copied()
    }

    /// Reads the current physical state of a spill that has not yet become an ECS component.
    pub(crate) fn pending(&self, id: Entity) -> Option<&DroppedItem> {
        self.pending.get(&id)
    }

    /// Applies a committed displacement to a spill before the deferred spawn uses its final pose.
    pub(crate) fn move_pending(&mut self, id: Entity, offset: Vec3) {
        if let Some(item) = self.pending.get_mut(&id) {
            item.wake(offset);
            let center = item.position();
            self.track(id, center);
        }
    }

    /// Makes the spill visible to subsequent edits now, then installs its final pose during playback.
    pub(crate) fn spill(
        &mut self,
        item: DroppedItem,
        commands: &mut Commands<'_, '_>,
    ) {
        let id = commands.spawn_empty().id();
        self.track(id, item.position());
        self.pending.insert(id, item);
        commands.queue(move |world: &mut World| {
            let item = world
                .resource_mut::<Self>()
                .pending
                .remove(&id)
                .expect("each queued spill is materialized once");
            world.entity_mut(id).insert(item.bundle());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_chunk::Chunk;
    use voxel_inventory::{Item, ItemStack};

    /// Streaming includes corner contacts across negative coordinates while excluding interior bins in the neighbor.
    #[test]
    fn only_boundary_bins_of_neighbors_can_touch_an_arrival() {
        let mut world = World::new();
        let centers =
            [Vec3::splat(-0.05), Vec3::splat(-12.5), Vec3::splat(20.5)];
        let ids = centers.map(|center| {
            world
                .spawn(
                    DroppedItem::new(
                        ItemStack {
                            item: Item::new(1, 64),
                            count: 1,
                        },
                        center,
                        Vec3::ZERO,
                    )
                    .unwrap(),
                )
                .id()
        });
        world.init_resource::<DropIndex>();
        let index = world.resource::<DropIndex>();
        let candidates: EntityHashSet = index
            .near_chunk(ChunkPos::default())
            .flat_map(|bin| index.in_bin(bin))
            .collect();
        assert_eq!(candidates, [ids[0], ids[2]].into_iter().collect());
        let edit: Vec<_> =
            DropBin::covering(Vec3::splat(20.), Vec3::splat(22.))
                .flat_map(|bin| index.in_bin(bin))
                .collect();
        assert_eq!(edit, [ids[2]]);
    }

    /// Late initialization, component replacement, and despawn each leave exactly the live membership.
    #[test]
    fn membership_follows_component_lifetime() {
        let mut world = World::new();
        let item_at = |x| {
            DroppedItem::new(
                ItemStack {
                    item: Item::new(1, 64),
                    count: 1,
                },
                Vec3::X * x,
                Vec3::ZERO,
            )
            .unwrap()
        };
        let first = item_at(-0.5);
        let second = item_at(Chunk::SIZE as f32);
        let id = world.spawn(first).id();

        world.init_resource::<DropIndex>();
        assert!(
            world
                .resource::<DropIndex>()
                .in_chunk(first.chunk())
                .eq([id])
        );
        world.entity_mut(id).insert(second);
        let index = world.resource::<DropIndex>();
        assert_eq!(index.in_chunk(first.chunk()).count(), 0);
        assert!(index.in_chunk(second.chunk()).eq([id]));

        // Despawn must remove the last published bin even if the new position was never observed.
        *world.get_mut::<DroppedItem>(id).unwrap() = first;
        world.despawn(id);
        assert!(world.resource::<DropIndex>().is_empty());
    }
}
