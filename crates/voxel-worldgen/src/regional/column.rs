//! Cached horizontal columns and direct materialization of requested 32³ slices.
use super::{
    SITE_SPACING,
    ecology::Cave,
    erosion::Region,
    palette::Palette,
    profile::Cover,
    ruins::{Survey, Write},
    surface::{LandSites, Surface},
    trees::{Hanging, Tree},
};
use crate::WorldgenConfig;
use glam::I64Vec2;
use std::sync::Arc;
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{Biome, BiomeTile};
use voxel_chunk::{Chunk, ChunkPos, LocalPos, SkyScan};

const _: () = assert!(SkyScan::LAYERS <= u128::BITS as usize);
const _: () = assert!(Chunk::SIZE as i64 % SITE_SPACING == 0);

pub(super) struct Column {
    pub(super) surface: Surface,
    // Share the original samples with ruin clearance instead of probing the tile twice.
    pub(super) feature: BlockId,
    // Only slicing needs the passages. Carving stops short of the foundation.
    caves: [Option<Cave>; 3],
}

/// Store surface samples once rather than allocating all 116 vertical layers up front.
#[derive(TypedBuilder)]
pub(super) struct Tile {
    columns: Box<[Column]>,
    pub(super) biomes: Arc<BiomeTile>,
    trees: Vec<Tree>,
    /// Resolve sparse canopy columns once, including supports above a slice boundary.
    hangings: Vec<Hanging>,
    /// Absolute heights keep a crossing wall independent of vertical load order.
    ruins: Box<[Write]>,
    bottom: i32,
    cave_layers: u128,
    top: i32,
}

impl Tile {
    /// Sample the column footprint in world coordinates, then compute conservative layer limits.
    #[expect(
        clippy::indexing_slicing,
        reason = "The tile contains exactly one biome ID per column."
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
        // A column carries a biome ID only. Every renderer reads the same palette.
        let mut biomes = BiomeTile {
            cells: [Biome::Plains; BiomeTile::CELLS],
        };
        // Each 32x32 tile touches only a 5x5 lattice of land sites. Cache the
        // classifications on the stack; no neighbor loads or global locks are needed.
        const SIDE: usize = Chunk::SIZE as usize / SITE_SPACING as usize + 1;
        let mut sites = LandSites::<SIDE>::new(origin);
        let columns: Box<[Column]> = (0..BiomeTile::CELLS)
            .map(|index| {
                let side = Chunk::SIZE as usize;
                let x = index % side;
                let z = index / side;
                let p = origin + I64Vec2::new(x as i64, z as i64);
                let surface =
                    region.surface_with(config, p, |anchor| sites.slot(anchor));
                biomes.cells[index] = surface.biome;
                let feature = surface.scatter(config, p, ids);
                let caves = surface.caves(config, p, ids);
                let ground = surface.terrain.ground;
                // Dry columns reserve one extra cell for their ground cover.
                top = top.max(surface.terrain.top().max(ground + 1));
                // Do not fast-fill solid rock across a chunk containing canyon strata.
                let depth = match surface.cover {
                    Cover::RedRock => ids.strata.len() as i32,
                    _ => (config.dirt_depth + surface.profile.soil).max(0),
                };
                bottom = bottom.min(ground.saturating_sub(depth));
                for c in caves.iter().flatten() {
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
                    caves,
                }
            })
            .collect();
        let (trees, anchors) = Tree::grove(config, region, origin);
        let hangings = anchors
            .into_iter()
            .filter_map(|anchor| anchor.resolve(&trees, &columns, ids))
            .collect();
        for tree in &trees {
            top = top.max(tree.top());
        }
        // Count only this tile's highest write so empty upper slices can still return early.
        let ruins = Survey::new(config, region, ids, origin, &columns)
            .map_or_else(Box::default, |survey| survey.writes());
        if let Some(last) = ruins.last() {
            top = top.max(last.y);
        }
        Self::builder()
            .columns(columns)
            .biomes(Arc::new(biomes))
            .trees(trees)
            .hangings(hangings)
            .ruins(ruins)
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

    /// Skip homogeneous layers and allocate overlays only for actual aquatic plants.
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
        // Reuse the solid-rock bound before resolving the surface and its
        // extra site layers. Carve any tunnels through the filled prefix below.
        let start = y.max(self.bottom).min(y + Chunk::SIZE);
        cells[..BiomeTile::CELLS * (start - y).cast_unsigned() as usize]
            .fill(ids.rock);
        let mut overlays = Vec::new();
        for (index, column) in self.columns.iter().enumerate() {
            let terrain = column.surface.terrain;
            // Fill through the same cover or waterline used by the tile bounds.
            let end = terrain.top().max(terrain.ground + 1);
            for h in start..=end.min(y + Chunk::SIZE - 1) {
                let i =
                    index + BiomeTile::CELLS * (h - y).cast_unsigned() as usize;
                cells[i] = column.at(h, ids, depth);
            }
            // Clip the merged tunnels to this vertical slice. Only an actual
            // passage floor may hold a feature, even if the roof crosses a chunk.
            for cave in column.caves.iter().flatten() {
                for h in (cave.floor + 1).max(y)..cave.roof.min(y + Chunk::SIZE)
                {
                    let i = index
                        + BiomeTile::CELLS * (h - y).cast_unsigned() as usize;
                    cells[i] = if h == cave.floor + 1 {
                        cave.feature
                    } else {
                        BlockId::AIR
                    };
                }
            }
            // There is at most one submerged decoration in this horizontal column.
            let base = terrain.ground + 1 - y;
            if terrain.water.is_some()
                && (0..Chunk::SIZE).contains(&base)
                && column.feature != BlockId::AIR
            {
                let slot =
                    index + BiomeTile::CELLS * base.cast_unsigned() as usize;
                overlays.push((
                    LocalPos::from_index(slot).expect("bounded water cell"),
                    column.feature,
                ));
            }
        }
        for tree in &self.trees {
            tree.draw(y, ids, &self.columns, &mut *cells);
        }
        // All overlapping crowns take precedence over a hanging decoration.
        for hanging in &self.hangings {
            hanging.draw(y, &mut *cells);
        }
        // Most tiles have no ruins. Keep the larger layouts' sparse pass off the hot path.
        if !self.ruins.is_empty() {
            self.draw_ruins(y, &mut cells);
        }
        Chunk::from(cells).with_overlays(overlays.into_iter().collect())
    }

    /// Apply only the absolute courses in this slice, after trees and their hangings.
    #[cold]
    #[expect(
        clippy::indexing_slicing,
        reason = "The survey clips each column and the sorted range bounds the layer."
    )]
    fn draw_ruins(&self, y: i32, cells: &mut [BlockId; Chunk::VOLUME]) {
        let first = self.ruins.partition_point(|write| write.y < y);
        for write in self.ruins[first..]
            .iter()
            .take_while(|write| write.y < y + Chunk::SIZE)
        {
            let column = usize::from(write.column);
            let i = column
                + BiomeTile::CELLS * (write.y - y).cast_unsigned() as usize;
            // A branch or hanging here means the full-site clearance proof failed.
            debug_assert!(
                cells[i] == BlockId::AIR
                    || cells[i] == self.columns[column].feature
            );
            cells[i] = write.state;
        }
    }
}

impl Column {
    /// Select rock, soil, vegetation and water without baking any color into the cell.
    fn at(&self, y: i32, ids: &Palette, depth: i32) -> BlockId {
        let s = self.surface;
        let ground = s.terrain.ground;
        if y > ground {
            return if s.terrain.water.is_some() {
                ids.water
            } else {
                self.feature
            };
        }
        s.substrate(y, ids, depth)
    }
}

impl Surface {
    /// Use the same top block and stratum selection for near and distant terrain.
    // The foundation check adds a call site. Keep the hot slice loop from
    // copying a whole Surface into a separate call for every rock voxel.
    #[inline]
    pub(super) fn substrate(
        self,
        y: i32,
        ids: &Palette,
        depth: i32,
    ) -> BlockId {
        let s = self;
        let ground = self.terrain.ground;
        // Height selects an actual block ID. Anchor layers to world Y so adjacent
        // slopes and independent vertical chunks agree at every shared elevation.
        if s.cover == Cover::RedRock && ground - y < ids.strata.len() as i32 {
            let band = y.rem_euclid(ids.strata.len() as i32) as usize;
            return *ids.strata.get(band).expect("wrapped stratum index");
        }
        if ground - y > (depth + s.profile.soil).max(0) {
            return ids.rock;
        }
        match s.cover {
            Cover::Cliff | Cover::RedRock => ids.rock,
            Cover::Ice => ids.ice,
            Cover::Sand => ids.sand,
            Cover::Snow if y == ground => ids.snow,
            Cover::Meadow if y == ground => ids.grass,
            Cover::Snow | Cover::Meadow | Cover::Mud => ids.earth,
        }
    }
}
