//! Vanilla water flow: scheduled fluid ticks that spread, fall, refill and drain.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use bevy::prelude::*;
use voxel_block::{BlockId, BlockRegistry, FluidLevel};

use crate::{ReadVoxels, VoxelWorld};

/// Fluid cells waiting for their tick, in due order, like vanilla scheduled fluid ticks.
#[derive(Debug, Default, Resource)]
pub struct FluidTicks {
    /// Time of the latest flow step; new ticks fall due one delay after it.
    clock: Duration,
    /// Cells in the order they were scheduled, with the time each falls due.
    queue: VecDeque<(Duration, IVec3)>,
    /// Cells in `queue`, so a cell is scheduled at most once at a time.
    scheduled: HashSet<IVec3>,
}

impl FluidTicks {
    /// Vanilla water tick delay of 5 game ticks.
    pub const DELAY: Duration = Duration::from_millis(250);
    /// Ticks run per flow step; the rest wait so a flood cannot stall a frame.
    const MAX_PER_STEP: usize = 4096;

    /// Schedules every fluid among `cell` and its six neighbors after `cell` changed, as
    /// Vanilla neighbor updates and `onPlace` do; `fluid` tells which cells hold one now.
    pub(crate) fn changed(
        &mut self,
        cell: IVec3,
        fluid: impl Fn(IVec3) -> bool,
    ) {
        let due = self.clock + Self::DELAY;
        for at in std::iter::once(cell)
            .chain(voxel_block::Face::ALL.map(|side| cell + side.normal()))
        {
            if fluid(at) && self.scheduled.insert(at) {
                self.queue.push_back((due, at));
            }
        }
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

    /// Retries a tick that read an unloaded cell once the next delay passes.
    pub(crate) fn postpone(&mut self, cell: IVec3) {
        if self.scheduled.insert(cell) {
            self.queue.push_back((self.clock + Self::DELAY, cell));
        }
    }

    /// Pending ticks in due order, each with the time left until it falls due.
    pub(crate) fn pending(&self) -> impl Iterator<Item = (IVec3, Duration)> {
        self.queue
            .iter()
            .map(|(due, cell)| (*cell, due.saturating_sub(self.clock)))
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
        *ticks = Self::default();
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

/// One of the vanilla `FlowingFluid.tick` calls, planned against the loaded world. Reads see
/// the tick's own earlier writes, and reading an unloaded cell postpones the whole tick.
pub(crate) struct FlowTick<'a, F> {
    registry: &'a BlockRegistry,
    read: F,
    /// The ticking fluid's block, whose other states the tick writes.
    fluid: BlockId,
    writes: Vec<(IVec3, BlockId)>,
}

impl<'a, F: Fn(IVec3) -> Option<BlockId>> FlowTick<'a, F> {
    /// Vanilla water `slopeFindDistance`: how far sideways flow looks for a drop.
    const SLOPE_FIND_DISTANCE: u8 = 4;
    /// Slope distance meaning no drop in reach, like vanilla 1000.
    const NO_DROP: u8 = u8::MAX;
    /// Horizontal neighbors in vanilla `Direction.Plane.HORIZONTAL` order.
    const HORIZONTAL: [IVec3; 4] =
        [IVec3::NEG_Z, IVec3::X, IVec3::Z, IVec3::NEG_X];

    /// Plans ticks against blocks `read` returns, `None` for unloaded cells.
    pub(crate) fn new(registry: &'a BlockRegistry, read: F) -> Self {
        Self {
            registry,
            read,
            fluid: BlockId::AIR,
            writes: Vec::new(),
        }
    }

    /// Runs the tick of `cell` and returns the blocks to write in order, or `None` when an
    /// unloaded cell is in reach.
    pub(crate) fn run(mut self, cell: IVec3) -> Option<Vec<(IVec3, BlockId)>> {
        let id = self.block(cell)?;
        let Some(mut level) = self.registry.state(id).fluid else {
            return Some(Vec::new());
        };
        self.fluid = id;
        if !level.is_source() {
            match self.new_liquid(cell)? {
                None => {
                    self.write(cell, None);
                    return Some(self.writes);
                },
                Some(new) if new != level => {
                    self.write(cell, Some(new));
                    level = new;
                },
                Some(_) => {},
            }
        }
        self.spread(cell, level)?;
        Some(self.writes)
    }

    /// Block at `cell`, including this tick's earlier writes.
    fn block(&self, cell: IVec3) -> Option<BlockId> {
        self.writes
            .iter()
            .rev()
            .find(|(at, _)| *at == cell)
            .map(|&(_, id)| id)
            .or_else(|| (self.read)(cell))
    }

    /// The flow-relevant facts of `cell`.
    fn cell(&self, cell: IVec3) -> Option<FlowCell> {
        let state = self.registry.state(self.block(cell)?);
        let same = self.registry.state(self.fluid).block == state.block;
        Some(FlowCell {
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
    fn new_liquid(&self, cell: IVec3) -> Option<Option<FluidLevel>> {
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
                return Some(Some(FluidLevel::SOURCE));
            }
        }
        if self.cell(cell + IVec3::Y)?.fluid.is_some() {
            return Some(Some(FluidLevel::FALLING));
        }
        Some((amount > 1).then(|| FluidLevel::flowing(amount - 1)))
    }

    /// Vanilla `isWaterHole`: fluid at `cell` can drop into the cell below it.
    fn hole(&self, cell: IVec3) -> Option<bool> {
        Some(!self.cell(cell - IVec3::Y)?.solid)
    }

    /// Vanilla `spread`: fall into an open cell below, and spread sideways from a source,
    /// over a floor, or from a column fed by three sources.
    fn spread(&mut self, cell: IVec3, level: FluidLevel) -> Option<()> {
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
        } else if level.is_source() || !self.hole(cell)? {
            self.spread_to_sides(cell, level)?;
        }
        Some(())
    }

    /// Vanilla `spreadToSides`: flow into empty neighbors on the way to the nearest drop.
    fn spread_to_sides(
        &mut self,
        cell: IVec3,
        level: FluidLevel,
    ) -> Option<()> {
        // Falling fluid spreads as if it held 8, so it reaches 7 cells out.
        let amount = if level.is_falling() {
            FluidLevel::FULL - 1
        } else {
            level.amount() - 1
        };
        if amount == 0 {
            return Some(());
        }
        let mut best = Self::NO_DROP;
        let mut sides = Vec::with_capacity(Self::HORIZONTAL.len());
        for side in Self::HORIZONTAL {
            let next = cell + side;
            let neighbor = self.cell(next)?;
            if !neighbor.passable() {
                continue;
            }
            let distance = if self.hole(next)? {
                0
            } else {
                self.slope_distance(next, 1, -side)?
            };
            if distance < best {
                sides.clear();
            }
            if distance <= best {
                best = distance;
                sides.push((next, neighbor, self.new_liquid(next)?));
            }
        }
        // Fluid replaces only cells without fluid; existing flowing fluid adjusts on its own tick.
        for (next, neighbor, liquid) in sides {
            if neighbor.fluid.is_none() && liquid.is_some() {
                self.write(next, liquid);
            }
        }
        Some(())
    }

    /// Vanilla `getSlopeDistance`: steps from `cell` to the nearest drop within reach,
    /// never stepping back through `from`.
    fn slope_distance(
        &self,
        cell: IVec3,
        depth: u8,
        from: IVec3,
    ) -> Option<u8> {
        let mut best = Self::NO_DROP;
        for side in Self::HORIZONTAL {
            if side == from {
                continue;
            }
            let next = cell + side;
            if !self.cell(next)?.passable() {
                continue;
            }
            if self.hole(next)? {
                return Some(depth);
            }
            if depth < Self::SLOPE_FIND_DISTANCE {
                best = best.min(self.slope_distance(next, depth + 1, -side)?);
            }
        }
        Some(best)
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
            let Some(writes) = planned else {
                postponed += 1;
                if let Some(ticks) = self.fluids.as_deref_mut() {
                    ticks.postpone(cell);
                }
                continue;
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

    /// A world of blocks in a map, flowing by the same ticks and rules as loaded chunks.
    struct Pond {
        registry: BlockRegistry,
        blocks: HashMap<IVec3, BlockId>,
        ticks: FluidTicks,
        now: Duration,
        /// Cells at or east of this x read as unloaded.
        unloaded_from: Option<i32>,
    }

    impl Pond {
        /// Water, stone and a plant on a stone floor at y = 0 spanning `radius` around the origin.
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
            Self {
                registry,
                blocks,
                ticks: FluidTicks::default(),
                now: Duration::ZERO,
                unloaded_from: None,
            }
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

        /// Runs fluid ticks one delay at a time until none is due or `steps` pass.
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
                        Some(writes) => {
                            for (at, id) in writes {
                                self.set(at, id);
                            }
                        },
                        None => self.ticks.postpone(cell),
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

    /// Flow stops beside unloaded cells instead of treating them as air, and resumes once
    /// they load.
    #[test]
    fn flow_waits_for_unloaded_cells() {
        let mut pond = Pond::new(12);
        pond.unloaded_from = Some(4);
        pond.place(IVec3::Y, "water");
        pond.settle(100);
        assert!(!pond.ticks.queue.is_empty(), "ticks near the border wait");
        assert!(pond.wet().iter().all(|cell| cell.x < 4));
        pond.unloaded_from = None;
        pond.settle(100);
        assert!(pond.ticks.queue.is_empty());
        assert_diamond(&pond, IVec3::Y, 0);
    }
}
