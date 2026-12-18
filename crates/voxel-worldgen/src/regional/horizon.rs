//! Cheap samples for the horizon. A tile borrows one erosion solution and
//! never materializes a cave, a branch graph or an authoritative voxel chunk.
use super::{
    SITE_SPACING, Terrain,
    erosion::{REGION, Region},
    geology::{Layers, Stratigraphy},
    palette::Palette,
    profile::Cover,
    surface::LandSites,
    trees::{Species, TreeSite, Woodland},
};
use crate::{Biome, Rock};
use glam::{I64Vec2, IVec2, IVec3, Vec3};
use typed_builder::TypedBuilder;
use voxel_block::BlockId;

/// Absolute interfaces and top-to-bottom hosts exposed by a bare slope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DistantRock {
    /// The block at each cut already belongs to the next lower layer.
    pub cuts: [i32; 2],
    pub rocks: [Rock; 3],
}

impl From<Layers> for DistantRock {
    /// Leave the smoothed reference plane behind once both cuts are known.
    fn from(layers: Layers) -> Self {
        Self {
            cuts: layers.cuts,
            rocks: layers.rocks,
        }
    }
}

/// Inclusive uppermost natural block, using the same palette as terrain generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TypedBuilder)]
pub struct DistantPoint {
    pub height: i32,
    pub state: BlockId,
    pub biome: Biome,
    /// Only bare rock changes material along a slope. Gravel keeps its buried host's color.
    #[builder(default)]
    pub rock: Option<DistantRock>,
    /// Draw the actual world-height bands even if a steep edge crosses several layers.
    #[builder(default)]
    pub stratified: bool,
    /// Height of the tallest overhanging canopy in blocks. Only the four-block
    /// shadow lattice carries this value, even on the denser display grid.
    #[builder(default)]
    pub canopy_height: u8,
}

/// Silhouettes remain recognizable when a full branch is smaller than a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Canopy {
    Spire,
    Broad,
    Flat,
    Weeping,
    Palm,
}

impl From<Species> for Canopy {
    /// Reduce each growth habit to a profile for its distant crown.
    fn from(species: Species) -> Self {
        match species {
            _ if species.has_leader() => Self::Spire,
            Species::Palm => Self::Palm,
            Species::Acacia | Species::Baobab => Self::Flat,
            Species::Willow => Self::Weeping,
            _ => Self::Broad,
        }
    }
}

/// The base is tile-local in X and Z. Dimensions are trunk radius, leader
/// height and horizontal crown reach, in the same units as full trees.
#[derive(Debug, Clone, Copy, PartialEq, TypedBuilder)]
pub struct DistantTree {
    pub base: IVec3,
    pub dimensions: Vec3,
    pub lean: Vec3,
    pub canopy: Canopy,
    pub seed: u64,
    pub bark: BlockId,
    pub leaves: BlockId,
    pub cap: BlockId,
    pub biome: Biome,
}

/// Nested grids share all ridge and shadow samples with the finer slope mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DistantResolution {
    Coarse,
    Fine,
}

impl DistantResolution {
    /// Both grids divide the fixed tile extent exactly, including negative tiles.
    pub const fn step(self) -> i32 {
        match self {
            Self::Coarse => DistantTile::STEP,
            Self::Fine => DistantTile::STEP / 2,
        }
    }

    /// Include the high edge so neighboring workers reproduce the same endpoints.
    pub const fn side(self) -> usize {
        (DistantTile::SIZE / self.step() + 1).cast_unsigned() as usize
    }
}

/// Row-major, shared-edge terrain samples and a half-open set of tree roots.
#[derive(Debug, PartialEq)]
pub struct DistantTile {
    pub resolution: DistantResolution,
    pub points: Vec<DistantPoint>,
    pub trees: Vec<DistantTree>,
}

impl DistantTile {
    pub const SIZE: i32 = 256;
    /// Fixed shadow and survey spacing. A display tile uses its own resolution.
    pub const STEP: i32 = 4;
    pub const SIDE: usize = (Self::SIZE / Self::STEP + 1) as usize;
}

const _: () = assert!(
    REGION % DistantTile::SIZE == 0
        && DistantTile::SIZE as i64 % SITE_SPACING == 0
        && DistantTile::SIZE % DistantTile::STEP == 0
);

impl Terrain {
    /// Reuse the generation palette for the distant cliff texture.
    pub(crate) fn strata(&self) -> &[BlockId] {
        &self.palette.strata
    }

    /// Each tile owns its low edges. The extra high samples are reproduced
    /// by the adjacent tile, including across negative region boundaries.
    pub(crate) fn distant_tile(
        &self,
        key: IVec2,
        resolution: DistantResolution,
    ) -> Option<DistantTile> {
        let origin = key.as_i64vec2() * i64::from(DistantTile::SIZE);
        let owner = Region::key(
            i32::try_from(origin.x).ok()?,
            i32::try_from(origin.y).ok()?,
        );
        let region = self
            .regions
            .get(owner, || Region::build(&self.config, owner));
        // The inclusive high edge can ask for either anchor of its last cell.
        const SITES: usize =
            DistantTile::SIZE as usize / SITE_SPACING as usize + 2;
        let mut sites = LandSites::<SITES>::new(origin);
        // Reuse the regional plane and province anchors without requesting any near tiles.
        let mut strata = Stratigraphy::from((&self.config, region.as_ref()));
        // Refinement only inserts samples. The owner and climate lattice stay fixed.
        let side = resolution.side();
        let mut points = Vec::with_capacity(side.pow(2));
        for z in 0..side {
            for x in 0..side {
                let p = origin
                    + I64Vec2::new(x as i64, z as i64)
                        * i64::from(resolution.step());
                let surface = region
                    .surface_with(&self.config, p, |anchor| sites.slot(anchor));
                let terrain = surface.terrain;
                // Share the tree floor and landmark waterline at both resolutions.
                let height = terrain.top();
                let (state, rock) = if height > terrain.ground {
                    (self.palette.water, None)
                } else {
                    // Use the same unmineralized substrate as the near field. Only bare
                    // columns and gravel need a province lookup, never a vein replay.
                    let depth = self.config.dirt_depth;
                    let bare = height <= surface.raw_top(&self.palette, depth);
                    let layers = if bare || surface.cover == Cover::Gravel {
                        strata.layers(p)
                    } else {
                        None
                    };
                    let state = surface.substrate(
                        height,
                        &self.palette,
                        depth,
                        layers.as_ref(),
                    );
                    (state, layers.filter(|_| bare).map(DistantRock::from))
                };
                points.push(
                    DistantPoint::builder()
                        .height(height)
                        .state(state)
                        .biome(surface.biome)
                        .rock(rock)
                        .stratified(
                            height == terrain.ground
                                && surface.cover == Cover::RedRock
                                && !self.palette.strata.is_empty(),
                        )
                        .build(),
                );
            }
        }
        let mut tile = DistantTile {
            resolution,
            points,
            trees: Vec::new(),
        };
        let woodland = Woodland {
            config: &self.config,
            region: &region,
            origin,
        };
        // The horizon consumes all roots in order, while ruin checks may stop early.
        for site in woodland.sites(DistantTile::SIZE) {
            tile.add_tree(site, &self.palette);
        }
        Some(tile)
    }
}

impl DistantTile {
    /// Include every overlapping canopy in the height map. Only the tile
    /// containing the base emits geometry for this tree.
    fn add_tree(&mut self, site: TreeSite, palette: &Palette) {
        let (dimensions, lean) = site.silhouette();
        let TreeSite {
            root,
            surface,
            species,
            seed,
            ..
        } = site;
        // The height field, unlike the geometry, includes neighboring
        // crowns. Subtract in local integers before applying the lean
        // so seam samples agree exactly on both sides of a tile.
        let base = surface.terrain.ground + 1;
        let span = (dimensions.z * 0.83).max(2.5);
        let reach = (span + lean.length()).ceil() as i32;
        // Shadow texels always use the coarse lattice, regardless of mesh density.
        const LAST: i32 = (DistantTile::SIDE - 1) as i32;
        let stride = DistantTile::STEP / self.resolution.step();
        let lo = (root - reach)
            .div_euclid(IVec2::splat(DistantTile::STEP))
            .max(IVec2::ZERO);
        let hi = (root + reach)
            .div_euclid(IVec2::splat(DistantTile::STEP))
            .min(IVec2::splat(LAST));
        for z in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let offset = (IVec2::new(x, z) * DistantTile::STEP - root)
                    .as_vec2()
                    - glam::Vec2::new(lean.x, lean.z) * 0.7;
                let r2 = offset.length_squared() / (span * span);
                if r2 > 1. {
                    continue;
                }
                let index = usize::try_from(
                    (z * self.resolution.side() as i32 + x) * stride,
                )
                .expect("nonnegative clipped canopy index");
                let point =
                    self.points.get_mut(index).expect("clipped canopy texel");
                let top =
                    base + (dimensions.y * (1.06 - 0.34 * r2)).round() as i32;
                point.canopy_height = point.canopy_height.max(
                    u8::try_from((top - point.height).max(0))
                        .unwrap_or(u8::MAX),
                );
            }
        }
        if root.min_element() < 0 || root.max_element() >= DistantTile::SIZE {
            return;
        }
        let timber = palette[species];
        let cap = if surface.cover == Cover::Snow {
            timber.frost
        } else {
            timber.leaves
        };
        self.trees.push(
            DistantTree::builder()
                .base(IVec3::new(root.x, base, root.y))
                .dimensions(dimensions)
                .lean(lean)
                .canopy(species.into())
                .seed(seed)
                .bark(timber.log)
                .leaves(timber.leaves)
                .cap(cap)
                .biome(surface.biome)
                .build(),
        );
    }
}
