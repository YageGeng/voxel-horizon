//! Cached horizontal columns and direct materialization of requested 32³ slices.
use super::{
    ecology::Cave, erosion::Region, palette::Palette, profile::Cover,
    surface::Surface, trees::Tree,
};
use crate::WorldgenConfig;
use glam::I64Vec2;
use std::sync::Arc;
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{Biome, BiomeTile};
use voxel_chunk::{CellVisual, Chunk, ChunkPos, SkyScan};

const _: () = assert!(SkyScan::LAYERS <= u128::BITS as usize);

struct Column {
    surface: Surface,
    feature: BlockId,
    cave: Option<Cave>,
}

/// Store surface samples once rather than allocating all 116 vertical layers up front.
#[derive(TypedBuilder)]
pub(super) struct Tile {
    columns: Box<[Column]>,
    pub(super) biomes: Arc<BiomeTile>,
    trees: Vec<Tree>,
    bottom: i32,
    cave_layers: u128,
    top: i32,
}

impl Tile {
    /// Sample the column footprint in world coordinates, then compute conservative layer limits.
    #[expect(
        clippy::indexing_slicing,
        reason = "The 32 by 32 tile and its aligned sample grid are bounded by the loop."
    )]
    pub(super) fn build(
        config: &WorldgenConfig,
        region: &Region,
        ids: &Palette,
        origin: I64Vec2,
    ) -> Self {
        let mut bottom = i32::MAX;
        let mut top = i32::MIN;
        let mut cave_layers = 0_u128;
        // Extract IDs and shader samples while these cells are already hot in the worker.
        let mut biomes = BiomeTile {
            cells: [Biome::Plains; BiomeTile::CELLS],
            colors: config
                .biome_colors
                .as_ref()
                .map(|_| [[[0; 3]; 3]; BiomeTile::SAMPLES]),
        };
        let columns = (0..BiomeTile::CELLS)
            .map(|index| {
                let side = Chunk::SIZE as usize;
                let x = index % side;
                let z = index / side;
                let p = origin + I64Vec2::new(x as i64, z as i64);
                let surface = region.surface(config, p);
                biomes.cells[index] = surface.biome;
                let step = BiomeTile::SPACING as usize;
                if x.is_multiple_of(step)
                    && z.is_multiple_of(step)
                    && let (Some(grid), Some(colors)) =
                        (&mut biomes.colors, surface.colors)
                {
                    grid[x / step + BiomeTile::SIDE * (z / step)] =
                        colors.into();
                }
                let feature = surface.scatter(config.seed, p, ids);
                let cave = surface.cave(config, p, ids);
                let ground = surface.terrain.ground;
                let water = surface.terrain.water.map_or(ground, |(_, y)| y);
                top = top.max(water.max(ground + 1));
                bottom = bottom.min(ground.saturating_sub(
                    (config.dirt_depth + surface.profile.soil).max(0) + 2,
                ));
                if let Some(c) = &cave {
                    // A vertical stack may contain hundreds of solid blocks between a
                    // high mountain and its tunnels. Mark only slices that intersect a cave.
                    for layer in (c.floor + 1).div_euclid(Chunk::SIZE)
                        ..=(c.roof - 1).div_euclid(Chunk::SIZE)
                    {
                        cave_layers |= 1_u128 << (layer - ChunkPos::MIN_Y);
                    }
                }
                Column {
                    surface,
                    feature,
                    cave,
                }
            })
            .collect();
        let trees = Tree::grove(config, region, origin);
        for tree in &trees {
            top = top.max(tree.top());
        }
        Self::builder()
            .columns(columns)
            .biomes(Arc::new(biomes))
            .trees(trees)
            .bottom(bottom)
            .cave_layers(cave_layers)
            .top(top)
            .build()
    }

    /// The interior surface is the same one used for spawn and ecology queries.
    pub(super) fn at(&self, x: i32, z: i32) -> Surface {
        let index = (x.rem_euclid(Chunk::SIZE)
            + Chunk::SIZE * z.rem_euclid(Chunk::SIZE))
        .cast_unsigned() as usize;
        self.columns.get(index).expect("tile index").surface
    }

    /// Skip homogeneous layers and retain a pigment plane only for visible materials.
    #[expect(
        clippy::indexing_slicing,
        reason = "Each layer has exactly 1024 columns and lies within the requested 32-cell span."
    )]
    pub(super) fn slice(&self, y: i32, ids: &Palette, depth: i32) -> Chunk {
        if y > self.top {
            return Chunk::Uniform(BlockId::AIR);
        }
        if y + Chunk::SIZE - 1 < self.bottom
            && self.cave_layers
                & (1_u128 << (y.div_euclid(Chunk::SIZE) - ChunkPos::MIN_Y))
                == 0
        {
            return Chunk::Uniform(ids.rock);
        }
        let mut cells = Box::new([BlockId::AIR; Chunk::VOLUME]);
        let mut colors = Box::new([CellVisual::Plain; Chunk::VOLUME]);
        for (index, column) in self.columns.iter().enumerate() {
            let terrain = column.surface.terrain;
            let end =
                terrain.water.map_or(terrain.ground + 1, |(_, level)| level);
            for h in y..=end.min(y + Chunk::SIZE - 1) {
                let i =
                    index + BiomeTile::CELLS * (h - y).cast_unsigned() as usize;
                (cells[i], colors[i]) = column.at(h, ids, depth);
            }
        }
        for tree in &self.trees {
            tree.draw(y, ids, &mut *cells, &mut *colors);
        }
        // The storage selector handles empty, sparse and dense planes in one pass.
        Chunk::from(cells).with_visuals(colors)
    }
}

impl Column {
    /// Keep submerged vegetation on the fluid cell and seal cave floors with solid rock.
    fn at(&self, y: i32, ids: &Palette, depth: i32) -> (BlockId, CellVisual) {
        let s = self.surface;
        let ground = s.terrain.ground;
        let depth = (depth + s.profile.soil).max(0);
        if y > ground {
            if s.terrain.water.is_some() {
                let overlay = if y == ground + 1 && self.feature != BlockId::AIR
                {
                    CellVisual::Submerged(self.feature)
                } else {
                    CellVisual::Plain
                };
                return (ids.water, overlay);
            }
            return (self.feature, CellVisual::Plain);
        }
        if let Some(cave) = &self.cave
            && y > cave.floor
            && y < cave.roof
        {
            let block = if y == cave.floor + 1 {
                cave.feature
            } else {
                BlockId::AIR
            };
            return (block, CellVisual::Plain);
        }
        if y == ground {
            let id = match s.cover {
                Cover::Cliff | Cover::RedRock => ids.rock,
                Cover::Ice => ids.ice,
                Cover::Mud => ids.earth,
                Cover::Sand => ids.sand,
                Cover::Meadow => ids.grass,
                Cover::Snow => ids.snow,
            };
            return (id, CellVisual::Pigment(s.color));
        }
        if ground - y <= depth && s.cover != Cover::Cliff {
            match s.cover {
                Cover::Sand => return (ids.sand, CellVisual::Pigment(s.color)),
                Cover::Ice => return (ids.ice, CellVisual::Pigment(s.color)),
                Cover::Mud => return (ids.earth, CellVisual::Pigment(s.color)),
                Cover::RedRock => {
                    // Align mineral strata in world space, independent of slope or region.
                    let shade = (y.div_euclid(3).rem_euclid(3) * 12) as u8;
                    return (
                        ids.rock,
                        CellVisual::Pigment(
                            s.color.map(|c| c.saturating_sub(shade)),
                        ),
                    );
                },
                _ => {},
            }
            return (ids.earth, CellVisual::Pigment([110, 78, 60]));
        }
        let color = if ground - y <= depth + 2 {
            CellVisual::Pigment(s.rock)
        } else {
            CellVisual::Plain
        };
        (ids.rock, color)
    }
}
