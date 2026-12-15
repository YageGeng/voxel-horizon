//! Vanilla water flow: scheduled fluid ticks that spread, fall, refill and drain.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use indexmap::IndexSet;
use voxel_block::{BlockId, BlockRegistry, FluidLevel};
use voxel_chunk::ChunkPos;

use crate::{ReadVoxels, VoxelWorld};

/// Fluid cells waiting for their tick, in due order, like vanilla scheduled fluid ticks.
#[derive(Debug, Default, Resource, typed_builder::TypedBuilder)]
#[builder(
    field_defaults(default),
    builder_method(vis = "pub(self)"),
    builder_type(vis = "pub(self)")
)]
pub struct FluidTicks {
    /// Time of the latest flow step; new ticks fall due one delay after it.
    clock: Duration,
    /// Cells in the order they were scheduled, with the time each falls due.
    queue: VecDeque<(Duration, IVec3)>,
    /// Only queued cells share a deadline. A local edit can invalidate a blocked search.
    scheduled: HashSet<IVec3>,
    /// The first missing chunk blocking each parked cell, for cancellation on edit.
    parked: HashMap<IVec3, ChunkPos>,
    /// Parked cells by missing chunk, ordered for saves and removable without a linear scan.
    waiting: BTreeMap<ChunkPos, IndexSet<IVec3>>,
}

impl FluidTicks {
    /// Vanilla water tick delay of 5 game ticks.
    pub const DELAY: Duration = Duration::from_millis(250);
    /// Natural drops can produce several thousand writes together. Bound each fixed
    /// step, carrying excess work forward in due order instead of delaying it a full tick.
    const MAX_PER_STEP: usize = 512;

    /// Schedules every fluid among `cell` and its six neighbors after `cell` changed, as
    /// Vanilla neighbor updates and `onPlace` do; `fluid` tells which cells hold one now.
    pub(crate) fn changed(
        &mut self,
        cell: IVec3,
        fluid: impl Fn(IVec3) -> bool,
    ) {
        for at in std::iter::once(cell)
            .chain(voxel_block::Face::ALL.map(|side| cell + side.normal()))
        {
            if fluid(at) {
                self.schedule(at);
            }
        }
    }

    /// Park a blocked tick unless an earlier write in this batch already queued a retry.
    fn park(&mut self, cell: IVec3, missing: ChunkPos) {
        if !self.scheduled.contains(&cell) && !self.parked.contains_key(&cell) {
            self.parked.insert(cell, missing);
            self.waiting.entry(missing).or_default().insert(cell);
        }
    }

    /// Resume only cells still waiting for this chunk, alongside the new outlets.
    pub(crate) fn resume(&mut self, pos: ChunkPos, edges: &mut Vec<IVec3>) {
        if let Some(cells) = self.waiting.remove(&pos) {
            for cell in cells {
                if self.parked.get(&cell) == Some(&pos) {
                    self.parked.remove(&cell);
                    edges.push(cell);
                }
            }
        }
    }

    /// Drop work owned by regenerated chunks in one pass per eviction batch. A missing
    /// neighbor can be regenerated without discarding a saved edit on the other side.
    pub(crate) fn discard_unedited(&mut self, unloaded: &HashSet<ChunkPos>) {
        if unloaded.is_empty() {
            return;
        }
        let keep =
            |cell: &IVec3| !unloaded.contains(&ChunkPos::from_world(*cell).0);
        self.queue.retain(|(_, cell)| {
            if keep(cell) {
                return true;
            }
            self.scheduled.remove(cell);
            false
        });
        self.waiting.retain(|_, cells| {
            cells.retain(|cell| {
                if keep(cell) {
                    return true;
                }
                self.parked.remove(cell);
                false
            });
            !cells.is_empty()
        });
    }

    /// Seed one step in coordinate order so worker completion order cannot break flow ties.
    pub(crate) fn seed(&mut self, edges: &mut Vec<IVec3>) {
        edges.sort_unstable_by_key(|p| (p.y, p.z, p.x));
        for cell in edges.drain(..) {
            self.schedule(cell);
        }
    }

    /// Check for active fluid work in a cube, excluding ticks blocked on unloaded terrain.
    #[must_use]
    pub fn pending_near(&self, eye: IVec3, radius: u32) -> bool {
        self.queue.iter().any(|(_, cell)| {
            cell.x.abs_diff(eye.x) <= radius
                && cell.z.abs_diff(eye.z) <= radius
                && cell.y.abs_diff(eye.y) <= radius
        })
    }

    /// Advances the clock to `now` and removes the ticks due by then, oldest first.
    pub(crate) fn take_due(&mut self, now: Duration) -> Vec<IVec3> {
        self.clock = now;
        let count = self
            .queue
            .iter()
            .take(Self::MAX_PER_STEP)
            .take_while(|(due, _)| *due <= now)
            .count();
        let due: Vec<IVec3> =
            self.queue.drain(..count).map(|(_, cell)| cell).collect();
        for cell in &due {
            self.scheduled.remove(cell);
        }
        due
    }

    /// Retry after a local change even if an earlier search reached an unloaded chunk.
    fn schedule(&mut self, cell: IVec3) {
        if self.scheduled.insert(cell) {
            // Remove the reverse index eagerly so an absent chunk cannot retain stale cells.
            if let Some(missing) = self.parked.remove(&cell)
                && let Some(cells) = self.waiting.get_mut(&missing)
            {
                cells.swap_remove(&cell);
                if cells.is_empty() {
                    self.waiting.remove(&missing);
                }
            }
            self.queue.push_back((self.clock + Self::DELAY, cell));
        }
    }

    /// Pending ticks in due order, each with the time left until it falls due.
    pub(crate) fn pending(&self) -> impl Iterator<Item = (IVec3, Duration)> {
        self.queue
            .iter()
            .map(|(due, cell)| (*cell, due.saturating_sub(self.clock)))
            // The existing save format only needs the origin and delay. Retrying after
            // restore will rediscover any chunk that is still missing.
            .chain(self.waiting.values().flatten().map(|&cell| (cell, Self::DELAY)))
    }

    /// Queues saved ticks, given in due order, to fall due their saved time after `now`.
    pub(crate) fn restore(
        &mut self,
        now: Duration,
        ticks: impl IntoIterator<Item = (IVec3, Duration)>,
    ) {
        self.clock = now;
        for (cell, left) in ticks {
            if self.scheduled.insert(cell) {
                self.queue.push_back((now + left, cell));
            }
        }
    }

    /// Runs the ticks due at this fixed step against the loaded world.
    pub(crate) fn flow(time: Res<'_, Time>, mut world: VoxelWorld<'_, '_>) {
        world.flow_fluids(time.elapsed());
    }

    /// Forgets the previous world's pending ticks.
    pub(crate) fn clear(mut ticks: ResMut<'_, Self>) {
        // Reset the queue and both parking indexes as a unit.
        *ticks = Self::builder().build();
    }
}

/// What the flow rules need to know about one loaded cell.
#[derive(Clone, Copy, Debug)]
struct FlowCell {
    /// Level of the ticking fluid; other fluids count as walls.
    fluid: Option<FluidLevel>,
    /// Whether the cell blocks motion, so no fluid can enter it.
    solid: bool,
}

impl FlowCell {
    /// Whether the cell holds a source of the ticking fluid.
    fn is_source(self) -> bool {
        self.fluid.is_some_and(FluidLevel::is_source)
    }

    /// Vanilla `canPassThrough`: fluid can enter or cross the cell, and it is no source.
    fn passable(self) -> bool {
        !self.solid && !self.is_source()
    }
}

/// Report the precise missing chunk to the scheduler without committing partial writes.
type FlowResult<T> = Result<T, ChunkPos>;

/// One of the vanilla `FlowingFluid.tick` calls, planned against the loaded world. Reads see
/// the tick's own earlier writes, and reading an unloaded cell postpones the whole tick.
#[derive(typed_builder::TypedBuilder)]
pub(crate) struct FlowTick<'a, F> {
    registry: &'a BlockRegistry,
    read: F,
    /// The ticking fluid's block, whose other states the tick writes.
    fluid: BlockId,
    writes: Vec<(IVec3, BlockId)>,
}

impl<'a, F: Fn(IVec3) -> Option<BlockId>> FlowTick<'a, F> {
    /// Horizontal neighbors in vanilla `Direction.Plane.HORIZONTAL` order.
    const HORIZONTAL: [IVec3; 4] =
        [IVec3::NEG_Z, IVec3::X, IVec3::Z, IVec3::NEG_X];

    /// Plans ticks against blocks `read` returns, `None` for unloaded cells.
    pub(crate) fn new(registry: &'a BlockRegistry, read: F) -> Self {
        Self::builder()
            .registry(registry)
            .read(read)
            .fluid(BlockId::AIR)
            .writes(Vec::new())
            .build()
    }

    /// Runs the tick of `cell` and returns the blocks to write in order, or the first
    /// missing chunk whose arrival can unblock the tick.
    pub(crate) fn run(
        mut self,
        cell: IVec3,
    ) -> FlowResult<Vec<(IVec3, BlockId)>> {
        let id = self.block(cell)?;
        let Some(mut level) = self.registry.state(id).fluid else {
            return Ok(Vec::new());
        };
        self.fluid = id;
        if !level.is_source() {
            match self.new_liquid(cell)? {
                None => {
                    self.write(cell, None);
                    return Ok(self.writes);
                },
                Some(new) if new != level => {
                    self.write(cell, Some(new));
                    level = new;
                },
                Some(_) => {},
            }
        }
        self.spread(cell, level)?;
        Ok(self.writes)
    }

    /// Block at `cell`, including this tick's earlier writes.
    fn block(&self, cell: IVec3) -> FlowResult<BlockId> {
        self.writes
            .iter()
            .rev()
            .find(|(at, _)| *at == cell)
            .map(|&(_, id)| id)
            .or_else(|| (self.read)(cell))
            .ok_or_else(|| ChunkPos::from_world(cell).0)
    }

    /// The flow-relevant facts of `cell`.
    fn cell(&self, cell: IVec3) -> FlowResult<FlowCell> {
        let state = self.registry.state(self.block(cell)?);
        let same = self.registry.state(self.fluid).block == state.block;
        Ok(FlowCell {
            fluid: state.fluid.filter(|_| same),
            solid: state.solid || (!same && state.fluid.is_some()),
        })
    }

    /// Records the ticking fluid at `level`, or air for `None`, as the next write.
    fn write(&mut self, cell: IVec3, level: Option<FluidLevel>) {
        let id = level.map_or(BlockId::AIR, |level| {
            self.registry
                .with_property(self.fluid, "level", &level.level().to_string())
                .unwrap_or(self.fluid)
        });
        self.writes.push((cell, id));
    }

    /// Vanilla `getNewLiquid`: what `cell` holds given its neighbors. Two sources beside a
    /// cell over a solid block or a source refill it, fluid above makes it fall, and
    /// otherwise it holds one less than its fullest horizontal neighbor.
    fn new_liquid(&self, cell: IVec3) -> FlowResult<Option<FluidLevel>> {
        let mut amount = 0;
        let mut sources = 0;
        for side in Self::HORIZONTAL {
            if let Some(level) = self.cell(cell + side)?.fluid {
                sources += u8::from(level.is_source());
                amount = amount.max(level.amount());
            }
        }
        if sources >= 2 {
            let below = self.cell(cell - IVec3::Y)?;
            if below.solid || below.is_source() {
                return Ok(Some(FluidLevel::SOURCE));
            }
        }
        if self.cell(cell + IVec3::Y)?.fluid.is_some() {
            return Ok(Some(FluidLevel::FALLING));
        }
        Ok((amount > 1).then(|| FluidLevel::flowing(amount - 1)))
    }

    /// Vanilla `isWaterHole`: fluid at `cell` can drop into the cell below it.
    fn hole(&self, cell: IVec3) -> FlowResult<bool> {
        Ok(!self.cell(cell - IVec3::Y)?.solid)
    }

    /// Vanilla `spread`: fall into an open cell below, and spread sideways from a source,
    /// over a floor, or from a column fed by three sources.
    fn spread(&mut self, cell: IVec3, level: FluidLevel) -> FlowResult<()> {
        let below = cell - IVec3::Y;
        let under = self.cell(below)?;
        if under.fluid.is_none() && !under.solid {
            // Fluid above always makes the open cell below fall or refill.
            if let Some(falling) = self.new_liquid(below)? {
                self.write(below, Some(falling));
            }
            let mut sources = 0;
            for side in Self::HORIZONTAL {
                sources += u8::from(self.cell(cell + side)?.is_source());
            }
            if sources >= 3 {
                self.spread_to_sides(cell, level)?;
            }
        } else if level.is_source() || under.solid {
            // Reuse the support already sampled above. A non-source over water
            // continues downward without also fanning out from the column.
            self.spread_to_sides(cell, level)?;
        }
        Ok(())
    }

    /// Vanilla `spreadToSides`: flow into empty neighbors on the way to the nearest drop.
    fn spread_to_sides(
        &mut self,
        cell: IVec3,
        level: FluidLevel,
    ) -> FlowResult<()> {
        // Falling fluid already reports a full amount and can spread seven cells again.
        if level.amount() <= 1 {
            return Ok(());
        }
        let sides = self.spread_directions(cell)?;
        for (i, side) in Self::HORIZONTAL.into_iter().enumerate() {
            // Siblings are never face neighbors, so these writes cannot feed each other.
            if sides & (1 << i) != 0
                && let Some(level) = self.new_liquid(cell + side)?
            {
                self.write(cell + side, Some(level));
            }
        }
        Ok(())
    }

    /// Returns the first-step mask for all shortest paths to a drop. Search one ring at
    /// a time so an unloaded cell beyond the winning distance cannot delay the waterfall.
    #[expect(
        clippy::indexing_slicing,
        clippy::cast_sign_loss,
        reason = "each offset within the search diamond enters the queue once, inside its bounding square"
    )]
    fn spread_directions(&self, cell: IVec3) -> FlowResult<u8> {
        // Vanilla searches four more steps from each candidate. At most 60 neighbors
        // fit in that diamond, so the queue and four-bit route masks live on the stack.
        const SLOPE_FIND_DISTANCE: usize = 4;
        const REACH: usize = 1 + SLOPE_FIND_DISTANCE;
        const WIDTH: usize = REACH * 2 + 1;
        let index = |p: IVec3| {
            (p.z + REACH as i32) as usize * WIDTH
                + (p.x + REACH as i32) as usize
        };
        let mut routes = [0u8; WIDTH * WIDTH];
        let mut queue = [IVec3::ZERO; 2 * REACH * (REACH + 1)];
        routes[index(IVec3::ZERO)] = u8::MAX;
        for (i, side) in Self::HORIZONTAL.into_iter().enumerate() {
            routes[index(side)] = 1 << i;
            queue[i] = side;
        }
        let (mut start, mut end) = (0, Self::HORIZONTAL.len());
        let mut empty = 0;
        for depth in 1..=REACH {
            let mut tail = end;
            let mut winners = 0;
            for i in start..end {
                let offset = queue[i];
                let via = routes[index(offset)];
                let neighbor = self.cell(cell + offset)?;
                if !neighbor.passable() {
                    continue;
                }
                // Existing flowing water can win a route, but only adjusts on its own tick.
                if depth == 1 && neighbor.fluid.is_none() {
                    empty |= via;
                }
                if self.hole(cell + offset)? {
                    winners |= via;
                } else if winners == 0 && depth < REACH {
                    for side in Self::HORIZONTAL {
                        let next = offset + side;
                        let paths = &mut routes[index(next)];
                        if *paths == 0 {
                            queue[tail] = next;
                            tail += 1;
                        }
                        // Equal-length routes meet before the next ring is processed.
                        // Earlier rings are never read again.
                        *paths |= via;
                    }
                }
            }
            if winners != 0 || empty == 0 {
                return Ok(winners & empty);
            }
            if tail == end {
                break;
            }
            (start, end) = (end, tail);
        }
        Ok(empty)
    }
}

impl VoxelWorld<'_, '_> {
    /// Runs the fluid ticks due at `now` and writes their results. Ticks that reach
    /// unloaded cells wait for them to load.
    fn flow_fluids(&mut self, now: Duration) {
        let Some(ticks) = self.fluids.as_deref_mut() else {
            return;
        };
        let due = ticks.take_due(now);
        let mut postponed = 0;
        for &cell in &due {
            let view = self.view();
            let planned =
                FlowTick::new(&self.blocks.0, |at| view.block(at)).run(cell);
            let writes = match planned {
                Ok(writes) => writes,
                Err(missing) => {
                    // Retry on a neighboring edit or when this specific chunk loads.
                    postponed += 1;
                    if let Some(ticks) = self.fluids.as_deref_mut() {
                        ticks.park(cell, missing);
                    }
                    continue;
                },
            };
            for (at, id) in writes {
                if let Err(err) = self.set_block(at, id) {
                    tracing::debug!(
                        "fluid tick at {} could not write {}: {}",
                        cell,
                        at,
                        err
                    );
                }
            }
        }
        if postponed > 0 {
            tracing::trace!(
                "postponed {} of {} fluid ticks beside unloaded chunks",
                postponed,
                due.len()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use voxel_block::{
        BlockDataFile, BlockStateFile, FromJson, ModelFile, RegistryBuilder,
        ResourceLocation, TextureRef, TextureTable,
    };

    use super::*;

    /// Repeated attempts to park a tick must not poll it or duplicate it on rejoin.
    #[test]
    fn parked_ticks_do_not_poll_or_duplicate_on_rejoin() {
        let mut ticks = FluidTicks::default();
        let at = IVec3::new(-1, 14, 3);
        let neighbor = ChunkPos::from_world(at + IVec3::X).0;
        ticks.park(at, neighbor);
        ticks.park(at, neighbor);
        let later = Duration::from_secs(600);
        assert!(ticks.take_due(later).is_empty());
        assert!(!ticks.pending_near(at, 1));
        assert_eq!(
            ticks.pending().collect::<Vec<_>>(),
            [(at, FluidTicks::DELAY)]
        );

        let mut restored = FluidTicks::default();
        restored.restore(later, ticks.pending());
        restored.seed(&mut vec![at]);
        let mut arrivals = Vec::new();
        ticks.resume(ChunkPos::from_world(at).0, &mut arrivals);
        assert!(arrivals.is_empty());
        ticks.resume(neighbor, &mut arrivals);
        assert_eq!(arrivals, [at]);
        arrivals.push(at);
        ticks.seed(&mut arrivals);
        for mut state in [ticks, restored] {
            assert!(state.pending_near(at, 0));
            assert_eq!(state.take_due(later + FluidTicks::DELAY), [at]);
            assert!(state.pending().next().is_none());
        }
    }

    /// Breaking the floor must drain a source even while its old slope search is blocked.
    #[test]
    fn neighbor_edit_wakes_a_parked_source_before_the_missing_chunk_arrives() {
        let mut pond = Pond::new(12);
        let source = IVec3::new(-4, 1, 0);
        pond.unloaded_from = Some(0);
        pond.place(source, "water");
        pond.settle(1);
        assert!(!pond.ticks.pending_near(source, 0));
        assert_eq!(pond.ticks.pending().count(), 1);

        let hole = source - IVec3::Y;
        pond.set(hole, BlockId::AIR);
        assert!(pond.ticks.pending_near(source, 0));
        assert_eq!(pond.ticks.pending().count(), 1);
        pond.settle(1);
        assert_eq!(pond.level(hole), Some(FluidLevel::FALLING.level()));
        let mut resumed = Vec::new();
        pond.ticks.resume(ChunkPos::default(), &mut resumed);
        assert!(resumed.is_empty(), "the old wait must be cancelled");
    }

    /// Unloading drops regenerable work but preserves active and blocked edits sharing a wait.
    #[test]
    fn unloading_forgets_only_ticks_owned_by_unedited_chunks() {
        use crate::{
            ChunkCoord, ChunkData, ChunkMap, ChunkPlanner, Edited,
            EditedChunks, StreamingConfig, StreamingStats,
        };
        use std::sync::Arc;
        use voxel_chunk::Chunk;

        let mut app = App::new();
        app.init_resource::<ChunkMap>()
            .init_resource::<EditedChunks>()
            .init_resource::<StreamingConfig>()
            .init_resource::<StreamingStats>()
            .init_resource::<ChunkPlanner>()
            .init_resource::<FluidTicks>()
            .add_systems(Update, ChunkMap::unload);
        let world = app.world_mut();
        world.resource_mut::<ChunkPlanner>().anchors =
            vec![ChunkPos::default().into()];
        let missing = ChunkPos(IVec3::X * 100);
        let clean = ChunkPos(missing.0 - IVec3::X);
        let edited = ChunkPos(missing.0 + IVec3::X);
        for pos in [clean, edited] {
            let mut entity = world.spawn((
                ChunkCoord(pos),
                ChunkData(Arc::new(Chunk::Uniform(BlockId::AIR))),
            ));
            if pos == edited {
                entity.insert(Edited);
            }
            let id = entity.id();
            world.resource_mut::<ChunkMap>().0.insert(pos, id);
            let mut ticks = world.resource_mut::<FluidTicks>();
            ticks.schedule(pos.origin());
            ticks.park(pos.origin() + IVec3::Y, missing);
        }
        app.update();
        assert!(app.world().resource::<ChunkMap>().0.is_empty());
        let mut ticks = app.world_mut().resource_mut::<FluidTicks>();
        let saved = ticks.pending().collect::<Vec<_>>();
        assert_eq!(
            saved,
            [
                (edited.origin(), FluidTicks::DELAY),
                (edited.origin() + IVec3::Y, FluidTicks::DELAY)
            ]
        );
        let mut restored = FluidTicks::default();
        restored.restore(Duration::ZERO, saved);
        assert_eq!(
            restored.take_due(FluidTicks::DELAY),
            [edited.origin(), edited.origin() + IVec3::Y]
        );
        // Regeneration must be free to schedule both formerly queued and parked cells.
        ticks.seed(&mut vec![clean.origin(), clean.origin() + IVec3::Y]);
        let mut resumed = Vec::new();
        ticks.resume(missing, &mut resumed);
        assert_eq!(resumed, [edited.origin() + IVec3::Y]);
        assert_eq!(
            ticks.take_due(FluidTicks::DELAY),
            [edited.origin(), clean.origin(), clean.origin() + IVec3::Y]
        );
    }

    /// Meeting a second outlet must not duplicate work or move it ahead of a backlogged tick.
    #[test]
    fn source_batches_have_a_stable_order_and_fixed_step_budget() {
        let mut ticks = FluidTicks::default();
        let end = i32::try_from(FluidTicks::MAX_PER_STEP).unwrap();
        let mut outlets =
            (0..=end).rev().map(|x| IVec3::X * x).collect::<Vec<_>>();
        outlets.push(IVec3::ZERO);
        ticks.seed(&mut outlets);
        let first = ticks.take_due(FluidTicks::DELAY);
        assert_eq!(first.len(), FluidTicks::MAX_PER_STEP);
        assert!(first.iter().map(|cell| cell.x).eq(0..end));
        assert_eq!(ticks.take_due(FluidTicks::DELAY), [IVec3::X * end]);
    }

    /// A world of blocks in a map, flowing by the same ticks and rules as loaded chunks.
    #[derive(typed_builder::TypedBuilder)]
    struct Pond {
        registry: BlockRegistry,
        blocks: HashMap<IVec3, BlockId>,
        #[builder(default)]
        ticks: FluidTicks,
        #[builder(default)]
        now: Duration,
        /// Cells at or east of this x read as unloaded.
        #[builder(default)]
        unloaded_from: Option<i32>,
    }

    impl Pond {
        /// Start the water fixture with an idle scheduler and a stone floor at y = 0.
        fn new(radius: i32) -> Self {
            let id = |s: &str| s.parse::<ResourceLocation>().unwrap();
            let cube = r##"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
                "up":{"texture":"block/t","cullface":"up"},"down":{"texture":"block/t","cullface":"down"},
                "north":{"texture":"block/t","cullface":"north"},"south":{"texture":"block/t","cullface":"south"},
                "east":{"texture":"block/t","cullface":"east"},"west":{"texture":"block/t","cullface":"west"}}}]}"##;
            let state = || {
                BlockStateFile::from_json(
                    r#"{"variants":{"":{"model":"block/cube"}}}"#,
                )
                .unwrap()
            };
            let data = [
                ("stone", r#"{"solid":true,"render_layer":"opaque"}"#),
                ("fern", r#"{"solid":false,"render_layer":"cutout"}"#),
                (
                    "water",
                    include_str!(
                        "../../../assets/content/data/horizon/block/water.json"
                    ),
                ),
            ];
            let registry = RegistryBuilder::builder()
                .states(&data.iter().map(|(n, _)| (id(n), state())).collect())
                .data(
                    &data
                        .iter()
                        .map(|(n, d)| {
                            (id(n), BlockDataFile::from_json(d).unwrap())
                        })
                        .collect(),
                )
                .models(&HashMap::from([(
                    id("block/cube"),
                    ModelFile::from_json(cube).unwrap(),
                )]))
                .textures(&TextureTable(HashMap::from([(
                    id("block/t"),
                    TextureRef::default(),
                )])))
                .tags(&BTreeMap::new())
                .build()
                .build()
                .unwrap();
            let stone = Self::named(&registry, "stone");
            let blocks = (-radius..=radius)
                .flat_map(|x| {
                    (-radius..=radius)
                        .map(move |z| (IVec3::new(x, 0, z), stone))
                })
                .collect();
            Self::builder().registry(registry).blocks(blocks).build()
        }

        /// Default state of the block called `name`.
        fn named(registry: &BlockRegistry, name: &str) -> BlockId {
            registry.default_state(registry.block_by_name(name).unwrap())
        }

        /// Block at `cell`, `None` past the unloaded border.
        fn read(&self, cell: IVec3) -> Option<BlockId> {
            if self.unloaded_from.is_some_and(|x| cell.x >= x) {
                return None;
            }
            Some(self.blocks.get(&cell).copied().unwrap_or(BlockId::AIR))
        }

        /// Writes like `VoxelWorld::set_block`: an equal state is no change.
        fn set(&mut self, cell: IVec3, id: BlockId) {
            if self.read(cell) == Some(id) {
                return;
            }
            self.blocks.insert(cell, id);
            let registry = &self.registry;
            let blocks = &self.blocks;
            self.ticks.changed(cell, |at| {
                blocks
                    .get(&at)
                    .is_some_and(|&id| registry.state(id).fluid.is_some())
            });
        }

        /// Places the block called `name` at `cell`.
        fn place(&mut self, cell: IVec3, name: &str) {
            self.set(cell, Self::named(&self.registry, name));
        }

        /// Run one delay at a time, parking blocked searches exactly as the world does.
        fn settle(&mut self, steps: usize) {
            for _ in 0..steps {
                self.now += FluidTicks::DELAY;
                let due = self.ticks.take_due(self.now);
                if due.is_empty() && self.ticks.queue.is_empty() {
                    return;
                }
                for cell in due {
                    match FlowTick::new(&self.registry, |at| self.read(at))
                        .run(cell)
                    {
                        Ok(writes) => {
                            for (at, id) in writes {
                                self.set(at, id);
                            }
                        },
                        // The fixture can deliver the missing chunk or wake the source by edit.
                        Err(missing) => self.ticks.park(cell, missing),
                    }
                }
            }
        }

        /// Water level at `cell`, `None` without water.
        fn level(&self, cell: IVec3) -> Option<u8> {
            let id = self.blocks.get(&cell)?;
            self.registry.state(*id).fluid.map(FluidLevel::level)
        }

        /// Every cell holding water.
        fn wet(&self) -> Vec<IVec3> {
            let mut cells: Vec<IVec3> = self
                .blocks
                .keys()
                .copied()
                .filter(|&cell| self.level(cell).is_some())
                .collect();
            cells.sort_unstable_by_key(|c| (c.y, c.z, c.x));
            cells
        }
    }

    /// Checks the flat diamond of flowing water around `center`: level = distance up to 7.
    fn assert_diamond(pond: &Pond, center: IVec3, center_level: u8) {
        for x in -9..=9 {
            for z in -9..=9 {
                let cell = center + IVec3::new(x, 0, z);
                let distance = (x.unsigned_abs() + z.unsigned_abs()) as u8;
                let expected = match distance {
                    0 => Some(center_level),
                    1..=7 => Some(distance),
                    _ => None,
                };
                assert_eq!(pond.level(cell), expected, "{cell}");
            }
        }
    }

    /// A source on a flat floor settles into the vanilla diamond of radius 7.
    #[test]
    fn source_on_flat_ground_spreads_seven_cells() {
        let mut pond = Pond::new(12);
        pond.place(IVec3::Y, "water");
        pond.settle(100);
        assert!(pond.ticks.queue.is_empty(), "flow settles");
        assert_diamond(&pond, IVec3::Y, 0);
        assert_eq!(pond.wet().len(), 113);
    }

    /// Water within four cells of a drop flows only toward it.
    #[test]
    fn flow_heads_only_for_the_nearest_drop() {
        let mut pond = Pond::new(12);
        let hole = IVec3::new(3, 0, 0);
        pond.set(hole, BlockId::AIR);
        pond.place(hole - IVec3::Y, "stone");
        pond.place(IVec3::Y, "water");
        pond.settle(100);
        assert_eq!(
            pond.wet(),
            [
                IVec3::new(3, 0, 0),
                IVec3::new(0, 1, 0),
                IVec3::new(1, 1, 0),
                IVec3::new(2, 1, 0),
                IVec3::new(3, 1, 0),
            ]
        );
        assert_eq!(pond.level(hole), Some(FluidLevel::FALLING.level()));
    }

    /// The first neighbor costs zero: two equally short routes to a fifth-cell drop tie.
    #[test]
    fn waterfall_search_counts_four_more_steps_after_each_neighbor() {
        for (distance, expected) in [
            (5, vec![IVec3::X, IVec3::Z]),
            (6, vec![IVec3::NEG_Z, IVec3::X, IVec3::Z, IVec3::NEG_X]),
        ] {
            let mut pond = Pond::new(12);
            // Each first step reaches the same hole by several shortest paths.
            pond.set(IVec3::new(distance - 2, 0, 2), BlockId::AIR);
            pond.place(IVec3::Y, "water");
            let writes = FlowTick::new(&pond.registry, |p| pond.read(p))
                .run(IVec3::Y)
                .unwrap();
            let steps: Vec<_> =
                writes.iter().map(|(p, _)| *p - IVec3::Y).collect();
            assert_eq!(steps, expected, "drop at distance {distance}");
        }
    }

    /// A known closer ledge wins without waiting for unrelated terrain beyond that distance.
    #[test]
    fn waterfall_nearby_drop_does_not_wait_for_distant_chunks() {
        let mut pond = Pond::new(12);
        pond.unloaded_from = Some(4);
        pond.set(IVec3::new(-2, 0, 0), BlockId::AIR);
        pond.place(IVec3::Y, "water");
        let writes = FlowTick::new(&pond.registry, |p| pond.read(p))
            .run(IVec3::Y)
            .expect("every route at least as short is loaded");
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, IVec3::Y - IVec3::X);
        assert_eq!(
            pond.registry.state(writes[0].1).fluid,
            Some(FluidLevel::flowing(7))
        );
    }

    /// A path through existing flowing water can beat a dry detour without replacing the flow.
    #[test]
    fn waterfall_keeps_following_an_established_stream() {
        let mut pond = Pond::new(8);
        let water = Pond::named(&pond.registry, "water");
        let stream = pond.registry.with_property(water, "level", "1").unwrap();
        pond.set(IVec3::Y, water);
        pond.set(IVec3::Y + IVec3::X, stream);
        pond.set(IVec3::X * 2, BlockId::AIR);
        let writes = FlowTick::new(&pond.registry, |p| pond.read(p))
            .run(IVec3::Y)
            .unwrap();
        assert!(
            writes.is_empty(),
            "a dry bypass widened the stream: {writes:?}"
        );
    }

    /// Two sources can refill supported water even under a fall, but never in mid-air.
    #[test]
    fn waterfall_source_conversion_needs_support_and_precedes_falling() {
        let mut pond = Pond::new(8);
        let at = IVec3::Y * 2;
        for offset in [IVec3::NEG_X, IVec3::X, IVec3::Y] {
            pond.place(at + offset, "water");
        }
        let water = Pond::named(&pond.registry, "water");
        let flowing = pond.registry.with_property(water, "level", "4").unwrap();
        pond.set(at, flowing);
        for (under, expected) in [
            (BlockId::AIR, FluidLevel::FALLING),
            (flowing, FluidLevel::FALLING),
            (water, FluidLevel::SOURCE),
            (Pond::named(&pond.registry, "stone"), FluidLevel::SOURCE),
        ] {
            pond.set(at - IVec3::Y, under);
            let writes = FlowTick::new(&pond.registry, |p| pond.read(p))
                .run(at)
                .unwrap();
            assert_eq!(writes[0].0, at);
            assert_eq!(pond.registry.state(writes[0].1).fluid, Some(expected));
        }
    }

    /// A walled source in the air falls as a full column, then spreads seven cells over
    /// the floor. (An open source would first spill one cell to each side, as in vanilla.)
    #[test]
    fn falling_water_lands_and_spreads() {
        let mut pond = Pond::new(12);
        let source = IVec3::new(0, 5, 0);
        for side in FlowTick::<fn(IVec3) -> Option<BlockId>>::HORIZONTAL {
            pond.place(source + side, "stone");
        }
        pond.place(source, "water");
        pond.settle(100);
        for y in 1..5 {
            assert_eq!(pond.level(IVec3::new(0, y, 0)), Some(8), "y {y}");
        }
        assert_diamond(&pond, IVec3::Y, 8);
    }

    /// Two sources over a floor refill the cell between them, and plants wash away.
    #[test]
    fn two_sources_refill_the_cell_between() {
        let mut pond = Pond::new(12);
        let between = IVec3::new(1, 1, 0);
        pond.place(between, "fern");
        pond.place(IVec3::Y, "water");
        pond.place(IVec3::new(2, 1, 0), "water");
        pond.settle(100);
        assert_eq!(pond.level(between), Some(0));
    }

    /// Removing the source drains every flowing cell it fed.
    #[test]
    fn flowing_water_drains_without_its_source() {
        let mut pond = Pond::new(12);
        pond.place(IVec3::Y, "water");
        pond.settle(100);
        pond.set(IVec3::Y, BlockId::AIR);
        pond.settle(100);
        assert!(pond.wet().is_empty());
        assert!(pond.ticks.queue.is_empty());
    }

    /// Flow waits for the real seam to join without polling in the meantime.
    #[test]
    fn flow_waits_for_unloaded_cells() {
        let mut pond = Pond::new(12);
        let source = IVec3::new(-4, 1, 0);
        pond.unloaded_from = Some(0);
        pond.place(source, "water");
        pond.settle(100);
        assert!(!pond.ticks.pending_near(source, 4));
        assert_eq!(pond.wet(), [source]);
        pond.unloaded_from = None;
        let mut arrivals = Vec::new();
        pond.ticks.resume(ChunkPos::default(), &mut arrivals);
        assert_eq!(arrivals, [source]);
        pond.ticks.seed(&mut arrivals);
        pond.settle(100);
        assert!(pond.ticks.pending().next().is_none());
        assert_diamond(&pond, source, 0);
    }
}
