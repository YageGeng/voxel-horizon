//! Pick twigs on complete trees and resolve only the selected canopy columns.
use super::{Branch, Cover, Species, Tree, TreeSite, hash, unit, voxel::Part};
use crate::{
    Biome,
    regional::{column::Column, palette::Palette},
};
use glam::{I64Vec2, IVec2, Vec3Swizzles};
use std::ops::Range;
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{BiomeTile, Chunk};

/// A single wetland tangle cannot support another link of a vine.
#[derive(Debug, PartialEq)]
enum Ornament {
    Tangle,
    Vine(i32),
    JungleLeaves,
    Hive,
}

/// A terminal shoot chosen before branches are clipped to the tile.
/// Region overlap checks compare complete groves, including all candidate anchors.
#[derive(Debug, PartialEq, TypedBuilder)]
pub(in super::super) struct Anchor {
    species: Species,
    root: IVec2,
    point: IVec2,
    ornament: Ornament,
}

/// A continuous run in one tile column, stored once for all vertical slices.
pub(in super::super) struct Hanging {
    column: usize,
    heights: Range<i32>,
    state: BlockId,
}

impl TreeSite {
    // One lottery per tree keeps canopy density independent of terminal branch count.
    const MANGROVE_CHANCE: f32 = 0.38;
    const WILLOW_CHANCE: f32 = 0.26;
    const RAINFOREST_CHANCE: f32 = 0.40;
    const HIVE_CHANCE: f32 = 0.045;
    const WET_FOREST_CHANCE: f32 = 0.095;
    const WET_MOISTURE: f32 = 0.65;

    /// Allocate disjoint probabilities to a single nest and trailing greenery.
    fn hanging_chances(&self) -> (f32, f32) {
        let surface = self.surface;
        if surface.cover == Cover::Snow {
            return (0., 0.);
        }
        match self.species {
            Species::Mangrove => (0., Self::MANGROVE_CHANCE),
            Species::Willow => (0., Self::WILLOW_CHANCE),
            Species::Kapok | Species::Chestnut
                if surface.biome == Biome::Rainforest =>
            {
                (0., Self::RAINFOREST_CHANCE)
            },
            Species::Oak
            | Species::Birch
            | Species::Chestnut
            | Species::Maple
            | Species::Cherry => {
                let wet = matches!(
                    surface.biome,
                    Biome::Forest | Biome::MixedForest | Biome::RiverValley
                ) && surface.moisture >= Self::WET_MOISTURE;
                (
                    Self::HIVE_CHANCE,
                    if wet { Self::WET_FOREST_CHANCE } else { 0. },
                )
            },
            _ => (0., 0.),
        }
    }

    /// Reserve one draw per root, independent of branch count, growth and chunk order.
    pub(super) fn anchors(
        &self,
        branches: &[Branch],
        pending: &mut Vec<Anchor>,
    ) {
        let (nests, greenery) = self.hanging_chances();
        // Negative channels are separate from the growth graph's bud paths.
        let bits = hash(0, I64Vec2::new(-1, 0), self.seed);
        let roll = unit(bits);
        if roll >= nests + greenery {
            return;
        }
        // Count the full set before clipping. A distant root must select the same
        // terminal branches even when only one of its shoots enters this tile.
        let tips: Vec<_> = branches
            .iter()
            .filter(|b| b.woody < 1. && b.leaf.x > 0.)
            .collect();
        if tips.is_empty() {
            return;
        }
        // Each root is visited once. Only this tree's earlier picks can duplicate a twig.
        let start = pending.len();
        let hive = roll < nests;
        let slots = if hive { 1 } else { 1 + bits % 3 };
        for slot in 0..slots {
            let pick = hash(0, I64Vec2::new(-1, 1 + slot as i64), self.seed);
            let index = (pick % tips.len() as u64) as usize;
            let tip = tips.get(index).expect("bounded terminal index");
            let point = self.root + tip.end.xz().round().as_ivec2();
            if point.min_element() < 0
                || point.max_element() >= Chunk::SIZE
                || pending
                    .get(start..)
                    .expect("current tree's anchors")
                    .iter()
                    .any(|a| a.point == point)
            {
                continue;
            }
            let ornament = if hive {
                Ornament::Hive
            } else if self.surface.biome == Biome::Rainforest
                && (pick >> 16) & 3 == 0
            {
                Ornament::JungleLeaves
            } else {
                // Share the maximum descent with the ruin clearance test.
                let length =
                    1 + ((pick >> 24) % Hanging::MAX_LENGTH as u64) as i32;
                if length == 1
                    && matches!(
                        self.species,
                        Species::Mangrove | Species::Willow
                    )
                {
                    Ornament::Tangle
                } else {
                    Ornament::Vine(length)
                }
            };
            pending.push(
                Anchor::builder()
                    .root(self.root)
                    .point(point)
                    .species(self.species)
                    .ornament(ornament)
                    .build(),
            );
        }
    }
}

impl Anchor {
    /// Reserve the surface itself and one cell for vegetation or the waterline.
    const CLEARANCE: i32 = 2;

    /// Reject buried shoots instead of moving their ornaments to a neighboring tree.
    /// Comparing all intersecting boughs also rules out hidden blockers above a seam.
    pub(in super::super) fn resolve(
        self,
        trees: &[Tree],
        columns: &[Column],
        ids: &Palette,
    ) -> Option<Hanging> {
        // Reject unbound ornaments and unsupported materials before walking any branches.
        let (state, length) = match self.ornament {
            Ornament::Vine(n) => (ids.liana, n),
            Ornament::Tangle => (ids.ensnaring_vines, 1),
            Ornament::JungleLeaves => (ids.jungle_leaves, 1),
            Ornament::Hive => (ids.beehive, 1),
        };
        if state == BlockId::AIR {
            return None;
        }
        let timber = ids[self.species];
        let leaves = ids.canopy_holders.contains(&timber.leaves);
        let wood = matches!(self.ornament, Ornament::Hive)
            && ids.canopy_holders.contains(&timber.log);
        if !leaves && !wood {
            return None;
        }
        let (support, owner, part) = trees
            .iter()
            .filter_map(|tree| tree.underside(self.point).map(|(y, part)| (y, tree, part)))
            // Wood overrides foliage at equal heights, then root order breaks ties.
            .min_by_key(|(y, _, part)| (*y, matches!(part, Part::Leaf(_))))?;
        if owner.root != self.root || support <= owner.ground + Self::CLEARANCE
        {
            return None;
        }
        // Vines grow from foliage. In particular, never hang them under the
        // low arch of a mangrove stilt that passes beneath a chosen twig.
        match part {
            Part::Leaf(_) if leaves => {},
            Part::Wood if wood => {},
            _ => return None,
        }
        let column = (self.point.x + self.point.y * Chunk::SIZE).cast_unsigned()
            as usize;
        let floor = columns.get(column)?.surface.terrain.top();
        let heights = (support - length).max(floor + Self::CLEARANCE)..support;
        (!heights.is_empty()).then_some(Hanging {
            column,
            heights,
            state,
        })
    }
}

impl Hanging {
    /// Reserve every possible link below a branch when testing a construction site.
    pub(super) const MAX_LENGTH: i32 = 4;

    /// Write only the part of the resolved air column owned by this vertical slice.
    pub(in super::super) fn draw(&self, bottom: i32, cells: &mut [BlockId]) {
        let lo = self.heights.start.max(bottom);
        let hi = self.heights.end.min(bottom + Chunk::SIZE);
        for y in (lo..hi).rev() {
            let index = self.column
                + BiomeTile::CELLS * (y - bottom).cast_unsigned() as usize;
            let cell = cells.get_mut(index).expect("clipped hanging column");
            if *cell != BlockId::AIR {
                break;
            }
            *cell = self.state;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regional::{erosion::Region, trees::growth::Growth};
    use std::path::Path;
    use voxel_assets::ContentRules;

    /// Measure the root lottery on a fixed crown so clipping and overlap cannot
    /// hide a density regression. A hive always uses the tree's only slot.
    #[test]
    fn canopy_trials_are_sparse_and_specific_to_habitat() {
        // Resolve the active worldgen pack through the same loader as the sibling tests.
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let config = serde_json::from_str(&rules.worldgen.0).unwrap();
        let region = Region::build(&config, (0, 0));
        let mut surface = region.surface(&config, I64Vec2::ZERO);
        surface.cover = Cover::Meadow;
        for (species, biome, moisture, percentage) in [
            (Species::Kapok, Biome::Rainforest, 0.9, 35..=45),
            (Species::Mangrove, Biome::Swamp, 0.9, 33..=43),
            (Species::Willow, Biome::Wetland, 0.8, 21..=31),
            (Species::Oak, Biome::Forest, 0.8, 10..=18),
            (Species::Birch, Biome::MixedForest, 0.5, 2..=7),
            (Species::Acacia, Biome::Savanna, 0.3, 0..=0),
            (Species::Pine, Biome::MixedForest, 0.8, 0..=0),
        ] {
            surface.biome = biome;
            surface.moisture = moisture;
            let branches = Growth::new(species, 0, 0.8).grow();
            let mut site = TreeSite::builder()
                .root(IVec2::splat(16))
                .surface(surface)
                .species(species)
                .seed(0)
                .density(0.8)
                .build();
            let mut decorated = 0;
            let mut hives = 0;
            let mut anchors = Vec::new();
            for seed in 0..4096 {
                site.seed = hash(config.seed, I64Vec2::new(seed, 0), 83);
                anchors.clear();
                site.anchors(&branches, &mut anchors);
                decorated += usize::from(!anchors.is_empty());
                assert!(anchors.len() <= 3);
                for anchor in &anchors {
                    match anchor.ornament {
                        Ornament::Hive => {
                            assert_eq!(anchors.len(), 1);
                            hives += 1;
                        },
                        Ornament::Tangle => assert!(matches!(
                            species,
                            Species::Mangrove | Species::Willow
                        )),
                        Ornament::Vine(n) => {
                            assert!((1..=4).contains(&n) && moisture >= 0.65);
                        },
                        Ornament::JungleLeaves => {
                            assert_eq!(biome, Biome::Rainforest)
                        },
                    }
                }
            }
            assert!(
                percentage.contains(&(decorated * 100 / 4096)),
                "{species:?}: {decorated}"
            );
            if matches!(species, Species::Oak | Species::Birch) {
                assert!((2..=7).contains(&(hives * 100 / 4096)));
            } else {
                assert_eq!(hives, 0);
            }
        }
    }
}
