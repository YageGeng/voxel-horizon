//! Grassland plants and loose stones cached alongside the finished terrain columns.
mod habitat;
mod loose;

pub(crate) use habitat::{Footprint, HabitatTile};
pub(crate) use loose::LooseTile;

use std::collections::HashMap;

use glam::IVec3;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos, LocalPos};

use crate::{TerrainGenerator, caves::CaveField};

const _: () = assert!(Chunk::VOLUME - 1 <= u16::MAX as usize);
const _: () = assert!(ChunkPos::MAX_Y - ChunkPos::MIN_Y <= u16::BITS as i32);

/// Each surface decoration takes six bytes, including the bit identifying its vertical chunk.
struct Plant {
    layer: u16,
    index: u16,
    id: BlockId,
}

/// A horizontal tile holds only the plants that passed the spatial distribution rules.
#[derive(Default)]
pub(crate) struct Meadow {
    sites: Vec<Plant>,
    layers: u16,
}

impl Plant {
    /// Decodes the index recorded from a valid chunk position when the plant was sampled.
    fn local(&self) -> LocalPos {
        LocalPos::from_index(usize::from(self.index))
            .expect("cached chunk cell index")
    }
}

impl Meadow {
    /// Keeps the final world-space choice only in the layer containing the visible plant.
    fn record(&mut self, cell: IVec3, plant: BlockId) {
        let (owner, local) = ChunkPos::from_world(cell);
        if plant != BlockId::AIR && owner.in_world() {
            let layer = 1 << (owner.0.y - ChunkPos::MIN_Y);
            self.layers |= layer;
            self.sites.push(Plant {
                layer,
                index: u16::try_from(local.index())
                    .expect("a chunk cell index fits in u16"),
                id: plant,
            });
        }
    }

    /// Custom cave profiles can cut through the grass itself, including just below a chunk boundary.
    pub(crate) fn exclude_surface_caves(
        &mut self,
        g: &TerrainGenerator,
        x0: i32,
        z0: i32,
    ) {
        if g.config.cave_min_depth >= 0 {
            return;
        }
        // Only these exceptional packs need the support chunk's interpolation grid. Sample each used layer once.
        let mut fields = HashMap::new();
        self.layers = 0;
        self.sites.retain(|site| {
            let y = ChunkPos::MIN_Y + site.layer.trailing_zeros() as i32;
            let local = site.local();
            let floor =
                IVec3::new(x0, y * Chunk::SIZE - 1, z0) + local.as_ivec3();
            let (owner, local) = ChunkPos::from_world(floor);
            let field = fields
                .entry(owner.0.y)
                .or_insert_with(|| CaveField::sample(&g.noise, owner.origin()));
            let supported =
                !field.is_cave(local.as_ivec3(), g.config.cave_threshold);
            if supported {
                self.layers |= site.layer;
            }
            supported
        });
    }

    /// Fills only empty cells after all neighboring tree crowns and trunks have been applied.
    pub(crate) fn place(&self, chunk_y: i32, chunk: &mut Chunk) {
        let layer = 1 << (chunk_y - ChunkPos::MIN_Y);
        if self.layers & layer == 0 {
            return;
        }
        for site in self.sites.iter().filter(|site| site.layer == layer) {
            let local = site.local();
            if chunk.get(local) == BlockId::AIR {
                chunk.set(local, site.id);
            }
        }
    }
}
