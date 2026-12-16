//! Project only the installed primary states. Overlays never replace the water above them.

use std::sync::Arc;

use voxel_block::{BlockId, BlockRegistry};
use voxel_chunk::{Biome, BiomeTile, CellEdit, Chunk, ChunkPos, LocalPos};

pub(super) const SIDE: i32 = Chunk::SIZE / 2;
pub(super) const AREA: usize = (SIDE * SIDE) as usize;

/// One bit per 2×2 footprint, independent of the number of edited vertical layers.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Mask([u64; AREA / 64]);

impl From<&[(u16, CellEdit)]> for Mask {
    /// Deduplicate all validated writes, including overlay changes, at map resolution.
    fn from(edits: &[(u16, CellEdit)]) -> Self {
        let mut result = Self::default();
        for &(index, _) in edits {
            let cell = LocalPos::from_index(usize::from(index))
                .expect("committed local edit")
                .as_ivec3();
            let pixel =
                (cell.x / 2 + SIDE * (cell.z / 2)).cast_unsigned() as usize;
            *result.0.get_mut(pixel / 64).expect("in-tile pixel") |=
                1 << (pixel % 64);
        }
        result
    }
}

impl Mask {
    pub(super) const ALL: Self = Self([u64::MAX; AREA / 64]);

    /// Visit only marked pixels in row-major order, including a partially dirty first row.
    pub(super) fn indices(self) -> impl Iterator<Item = usize> {
        self.0.into_iter().enumerate().flat_map(|(word, mut bits)| {
            std::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let bit = bits.trailing_zeros();
                bits &= bits - 1;
                Some(word * 64 + bit as usize)
            })
        })
    }

    /// Clear a single conflicted pixel after a synchronous rescan of the current mirror.
    pub(super) fn clear(&mut self, index: usize) {
        *self.0.get_mut(index / 64).expect("in-tile index") &=
            !(1 << (index % 64));
    }
}

impl std::ops::BitOrAssign for Mask {
    /// Coalesce multiple independent terrain revisions in one pending mask.
    fn bitor_assign(&mut self, rhs: Self) {
        for (word, extra) in self.0.iter_mut().zip(rhs.0) {
            *word |= extra;
        }
    }
}

impl std::ops::BitAnd for Mask {
    type Output = Self;

    /// Intersect a worker's footprint with edits committed after dispatch.
    fn bitand(mut self, rhs: Self) -> Self {
        for (word, other) in self.0.iter_mut().zip(rhs.0) {
            *word &= other;
        }
        self
    }
}

impl std::ops::Not for Mask {
    type Output = Self;

    /// Exclude conflicts without throwing away the rest of a completed tile.
    fn not(self) -> Self {
        Self(self.0.map(|word| !word))
    }
}

/// Public map colors never encode ore identities, ground items, or special locations in a map pixel.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Surface {
    #[default]
    Unknown,
    Empty,
    Grass,
    Leaves,
    Water,
    Earth,
    Wood,
    Sand,
    Stone,
    Ice,
    Snow,
    Other,
}

/// Map readers receive four bytes per explored pixel, with enough height for every in-world layer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Pixel {
    pub height: i16,
    pub surface: Surface,
    pub biome: Biome,
}

const _: () = assert!(size_of::<Pixel>() == 4);

/// Distinguish narrow bridge materials during voting without storing that detail in history.
#[derive(Clone, Copy)]
pub(super) struct Material {
    surface: Surface,
    deck: bool,
}

/// State-indexed lookup shared by all snapshots of this content pack.
#[derive(Default)]
pub(super) struct Materials(Vec<Option<Material>>);

impl Materials {
    /// An empty table is the lazy sentinel before the first complete stack is dispatched.
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Capture and projection must skip exactly the same transparent states.
    pub(super) fn get(&self, id: BlockId) -> Option<Material> {
        self.0.get(usize::from(id.0)).copied().flatten()
    }
}

impl From<&BlockRegistry> for Materials {
    /// Resolve tags and collision once, keeping non-colliding ground decoration transparent.
    fn from(registry: &BlockRegistry) -> Self {
        let tag =
            |name: &str| registry.tag(&name.parse().expect("map material tag"));
        let leaves = tag("leaves");
        let planks = tag("planks");
        let wood = tag("mineable/axe");
        let stone = tag("mineable/pickaxe");
        Self(
            (0..registry.state_count())
                .map(|index| {
                    let id = BlockId(u16::try_from(index).ok()?);
                    let state = registry.state(id);
                    let name = registry.block_of(id).name.path();
                    let tagged = |tag| registry.has_tag(id, tag);
                    let surface = if id == BlockId::AIR {
                        return None;
                    } else if state.fluid.is_some() {
                        Surface::Water
                    } else if leaves.is_some_and(tagged) {
                        Surface::Leaves
                    } else if state.collision.is_empty() {
                        return None;
                    } else {
                        match name {
                            "grass" | "veloren_grass" => Surface::Grass,
                            "snow" | "snowy_grass" | "veloren_snow"
                            | "veloren_art_snow" => Surface::Snow,
                            "glass" | "veloren_ice" => Surface::Ice,
                            "dirt" | "veloren_earth" => Surface::Earth,
                            "sand" | "veloren_sand" => Surface::Sand,
                            "gravel" => Surface::Stone,
                            _ if wood.is_some_and(tagged) => Surface::Wood,
                            _ if stone.is_some_and(tagged) => Surface::Stone,
                            _ => Surface::Other,
                        }
                    };
                    Some(Material {
                        surface,
                        deck: planks.is_some_and(tagged)
                            || matches!(name, "cobblestone" | "stone_slab"),
                    })
                })
                .collect(),
        )
    }
}

/// A short-lived snapshot shared with a worker. The persistent cache owns no chunks.
pub(super) struct Stack {
    pub layers: Vec<Arc<Chunk>>,
    pub biomes: Arc<BiomeTile>,
    pub materials: Arc<Materials>,
}

pub(super) type Pixels = Box<[Pixel; AREA]>;

impl Stack {
    /// Skip uniform air and decoration in O(1) per layer. Stop at the first visible host.
    fn top(&self, x: i32, z: i32) -> (Pixel, bool) {
        let biome = self.biomes.at(x, z);
        // Capture trims only the invisible top, so the first retained index is still MIN_Y.
        for (layer, chunk) in
            (ChunkPos::MIN_Y..ChunkPos::MAX_Y).zip(&self.layers).rev()
        {
            let hit = if let Some(id) = chunk.uniform() {
                self.materials.get(id).map(|m| (Chunk::SIZE - 1, m))
            } else {
                (0..Chunk::SIZE).rev().find_map(|y| {
                    let local = LocalPos::new(
                        x.cast_unsigned(),
                        y.cast_unsigned(),
                        z.cast_unsigned(),
                    )?;
                    self.materials.get(chunk.get(local)).map(|m| (y, m))
                })
            };
            if let Some((y, material)) = hit {
                let height = (layer * Chunk::SIZE + y) as i16;
                return (
                    Pixel {
                        height,
                        surface: material.surface,
                        biome,
                    },
                    material.deck,
                );
            }
        }
        (
            Pixel {
                height: (ChunkPos::MIN_Y * Chunk::SIZE - 1) as i16,
                surface: Surface::Empty,
                biome,
            },
            false,
        )
    }

    /// Vote by category, height, then northwest first. A raised deck can cross one water cell.
    pub(super) fn pixel(&self, index: usize) -> Pixel {
        let x = index as i32 % SIDE * 2;
        let z = index as i32 / SIDE * 2;
        let samples = [(x, z), (x + 1, z), (x, z + 1), (x + 1, z + 1)]
            .map(|(x, z)| self.top(x, z));
        let water = samples
            .iter()
            .filter(|(p, _)| p.surface == Surface::Water)
            .map(|(p, _)| p.height)
            .max();
        // max_by_key keeps the last tie. Reversing fixes the tie-breaker to (z, x) order.
        samples
            .iter()
            .rev()
            .max_by_key(|(pixel, deck)| {
                let bridge = *deck && water.is_some_and(|h| pixel.height > h);
                let votes = if bridge {
                    5
                } else {
                    samples
                        .iter()
                        .filter(|(p, _)| p.surface == pixel.surface)
                        .count()
                };
                (votes, pixel.height)
            })
            .expect("four surface samples")
            .0
    }

    /// Project just the requested footprints, leaving all other pixels unpublished.
    pub(super) fn project(&self, mask: Mask) -> Pixels {
        let mut pixels = Box::new([Pixel::default(); AREA]);
        for index in mask.indices() {
            *pixels.get_mut(index).expect("mask fits tile") = self.pixel(index);
        }
        pixels
    }
}
