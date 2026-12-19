//! World-addressed woodland. A root owns its entire tree, including branches that
//! enter other regions. Only the rasterizer knows about the requested chunk.
mod growth;
mod hangings;
mod species;
mod voxel;

use super::{
    TREE_REACH,
    erosion::Region,
    field::{hash, noise, unit},
    profile::Cover,
    surface::Surface,
};
use crate::WorldgenConfig;
use glam::{I64Vec2, IVec2, IVec3, Vec2, Vec3};
use growth::Growth;
use hangings::Anchor;
pub(super) use hangings::Hanging;
pub(super) use species::Species;
use typed_builder::TypedBuilder;
use voxel_chunk::Chunk;

/// A tapered woody axis. Terminal axes also carry a stretched envelope of leaves.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
struct Branch {
    start: Vec3,
    end: Vec3,
    radii: Vec2,
    /// Terminal twigs extend past the last log into the crown.
    #[builder(default = 1.)]
    woody: f32,
    #[builder(default)]
    leaf: Vec2,
}

const _: () = assert!(
    Branch::LEAF_PAD * Branch::LEAF_PAD >= Branch::LEAF_DISTANCE_SQUARED
);

impl Branch {
    // Round sqrt(1.25) up so bounds also cover disturbed leaf edges.
    const LEAF_DISTANCE_SQUARED: f32 = 1.25;
    const LEAF_PAD: f32 = 1.12;

    /// Conservative integer bounds include the largest positive edge perturbation.
    fn bounds(self) -> (IVec3, IVec3) {
        let mut pad =
            Vec3::new(self.leaf.x, self.leaf.y, self.leaf.x) * Self::LEAF_PAD;
        pad = pad.max(Vec3::splat(self.radii.max_element()));
        let low = (self.start.min(self.end) - pad).ceil().as_ivec3();
        let high = (self.start.max(self.end) + pad).floor().as_ivec3();
        (low, high)
    }

    /// Both rasterization and whole-site clearance must include the same crossing branches.
    fn heights_in(self, root: IVec2, last: i32) -> Option<(i32, i32)> {
        let (lo, hi) = self.bounds();
        (hi.x + root.x >= 0
            && hi.z + root.y >= 0
            && lo.x + root.x <= last
            && lo.z + root.y <= last)
            .then_some((lo.y, hi.y))
    }
}

/// All coordinates are relative to an integer root to preserve precision at distant seams.
#[derive(Debug, PartialEq, TypedBuilder)]
pub(super) struct Tree {
    root: IVec2,
    ground: i32,
    species: Species,
    snowy: bool,
    seed: u64,
    branches: Box<[Branch]>,
    bounds: (i32, i32),
}

/// Both levels of detail use the same terrain, site order and integer origin.
pub(super) struct Woodland<'a> {
    pub config: &'a WorldgenConfig,
    pub region: &'a Region,
    pub origin: I64Vec2,
}

/// A viable root with its local climate and stable per-tree randomness.
#[derive(TypedBuilder)]
pub(super) struct TreeSite {
    pub root: IVec2,
    pub surface: Surface,
    pub species: Species,
    pub seed: u64,
    density: f32,
}

impl TreeSite {
    /// Grow the same uncut graph for a terrain tile and a ruin footprint. Reject
    /// distant sites before allocating branches, even when their roots are off-tile.
    fn branches_reaching(&self, last: i32) -> Option<Vec<Branch>> {
        let growth = Growth::new(self.species, self.seed, self.density);
        let nearest = self.root.clamp(IVec2::ZERO, IVec2::splat(last));
        let distance = (self.root - nearest).abs().max_element();
        (distance == 0 || distance <= growth.horizontal_bound())
            .then(|| growth.grow())
    }

    /// Share maturity and competition for light with the detailed branch generator.
    pub(super) fn silhouette(&self) -> (Vec3, Vec3) {
        Growth::new(self.species, self.seed, self.density).silhouette()
    }
}

impl Woodland<'_> {
    const STRIDE: i64 = 14;

    /// Check complete root graphs before clipping to any one tile. Extra space
    /// above the roof protects ornaments even when their supports are off-slice.
    pub(super) fn obstructs(&self, side: i32, bottom: i32, top: i32) -> bool {
        let last = side - 1;
        // Stop selecting roots as soon as the entire site has been vetoed.
        self.sites(side).any(|site| {
            let root = site.root;
            if root.min_element() >= -2 && root.max_element() <= last + 2 {
                return true;
            }
            let Some(branches) = site.branches_reaching(last) else {
                return false;
            };
            let ground = site.surface.terrain.ground;
            branches
                .into_iter()
                .filter_map(|branch| branch.heights_in(root, last))
                .any(|(lo, hi)| {
                    hi + ground >= bottom
                        && lo + ground <= top + Hanging::MAX_LENGTH
                })
        })
    }

    /// Yield nearby roots lazily in the same row-major order for every consumer.
    pub(super) fn sites(&self, side: i32) -> impl Iterator<Item = TreeSite> {
        let last = side - 1;
        let edge = I64Vec2::splat(i64::from(TREE_REACH));
        let stride = I64Vec2::splat(Self::STRIDE);
        let lo = (self.origin - edge).div_euclid(stride);
        let hi = (self.origin + edge + I64Vec2::splat(i64::from(last)))
            .div_euclid(stride);
        let jitter = Self::STRIDE as u64 - 3;
        // Disabled tree generation must skip the entire candidate grid.
        let rows = (self.config.tree_chance != 0.).then_some(lo.y..=hi.y);
        rows.into_iter()
            .flatten()
            .flat_map(move |z| (lo.x..=hi.x).map(move |x| I64Vec2::new(x, z)))
            .filter_map(move |cell| {
                let bits = hash(self.config.seed, cell, 80);
                let root = cell * stride
                    + I64Vec2::new(
                        1 + (bits % jitter) as i64,
                        1 + ((bits >> 12) % jitter) as i64,
                    );
                let delta = (root - self.origin).as_ivec2();
                if delta.min_element() < -TREE_REACH
                    || delta.max_element() > last + TREE_REACH
                {
                    return None;
                }
                self.select(root, delta, unit(bits))
            })
    }

    /// Reject unsuitable soils, sparse stands and exposed banks before growth.
    fn select(
        &self,
        root: I64Vec2,
        delta: IVec2,
        roll: f32,
    ) -> Option<TreeSite> {
        let config = self.config;
        let region = self.region;
        let surface = region.surface(config, root);
        // Warm beaches admit the same palms with either shoreline material.
        let shore = matches!(surface.cover, Cover::Sand | Cover::Gravel);
        if surface.terrain.water.is_some()
            || !(shore
                || matches!(
                    surface.cover,
                    Cover::Snow | Cover::Meadow | Cover::Mud
                ))
            || (shore
                && (surface.biome != crate::Biome::Beach
                    || surface.temperature < 0.18))
            || surface.profile.trees == 0.
        {
            return None;
        }
        let density = surface.tree_density(config, root);
        if roll >= density {
            return None;
        }
        let seed = hash(config.seed, root, 83);
        let species = Species::select(
            surface,
            unit(seed),
            noise(config.seed, root.as_dvec2() / 113., 84),
        );
        // Leave walkable banks at the water's edge. Wetland trees can
        // grow closer to a shore than broad, shallow-rooted conifers.
        // Off-tile tree probes must stay inside the shared site margin.
        const MAX_GAP: i64 = 6;
        const _: () = assert!(MAX_GAP <= super::SITE_SPACING);
        let gap = match species {
            Species::Mangrove => 4,
            Species::Palm | Species::Willow => 2,
            _ => MAX_GAP,
        };
        if [I64Vec2::X, I64Vec2::Y, I64Vec2::NEG_X, I64Vec2::NEG_Y]
            .into_iter()
            .any(|axis| {
                let neighbor = region.sample(config, root + axis * gap).0;
                let inundated = neighbor.water.is_some_and(|(_, level)| {
                    species != Species::Mangrove || level - neighbor.ground > 3
                });
                inundated
                    || (neighbor.ground - surface.terrain.ground).abs() > 7
            })
        {
            return None;
        }
        Some(
            TreeSite::builder()
                .root(delta)
                .surface(surface)
                .species(species)
                .seed(seed)
                .density(density)
                .build(),
        )
    }
}

impl Tree {
    const LAST: i32 = Chunk::SIZE - 1;

    /// Grow full branches only for roots whose crowns may reach this chunk.
    pub(super) fn grove(
        config: &WorldgenConfig,
        region: &Region,
        origin: I64Vec2,
    ) -> (Vec<Self>, Vec<Anchor>) {
        let mut trees = Vec::new();
        let mut anchors = Vec::new();
        let woodland = Woodland {
            config,
            region,
            origin,
        };
        for site in woodland.sites(Chunk::SIZE) {
            // Use the same horizontal bounds as a whole-site obstruction check.
            let Some(mut branches) = site.branches_reaching(Self::LAST) else {
                continue;
            };
            // Draw from the complete graph so the tile boundary never rerolls a twig.
            // The resolved palette decides which ornaments are available.
            site.anchors(&branches, &mut anchors);
            let mut bounds = (i32::MAX, i32::MIN);
            branches.retain(|branch| {
                // Clip only after retaining the same full bounds used by site clearance.
                let Some((low, high)) =
                    branch.heights_in(site.root, Self::LAST)
                else {
                    return false;
                };
                bounds.0 = bounds.0.min(low);
                bounds.1 = bounds.1.max(high);
                true
            });
            if !branches.is_empty() {
                trees.push(
                    Self::builder()
                        .root(site.root)
                        .ground(site.surface.terrain.ground)
                        .species(site.species)
                        .snowy(site.surface.cover == Cover::Snow)
                        .seed(site.seed)
                        .branches(branches.into_boxed_slice())
                        .bounds(bounds)
                        .build(),
                );
            }
        }
        (trees, anchors)
    }

    /// Highest possible leaf or leader in the cached column.
    pub(super) fn top(&self) -> i32 {
        self.ground + self.bounds.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regional::{column::Tile, palette::Palette};
    use glam::Vec3Swizzles;
    use std::path::Path;
    use voxel_assets::ContentRules;
    use voxel_chunk::LocalPos;

    include!("../../../tests/fixtures/canopy.rs");

    /// The lower tip of a real vine has no branch in its slice. Its remote
    /// root and full graph must still veto construction below the support.
    #[test]
    fn clearance_preserves_incoming_wood_and_hanging_tips() {
        // TERRAIN_REVISION 14 on the shipping seed. This four-link liana hangs
        // from a leaf at Y=160, on the other side of a vertical chunk boundary.
        const SEAM_LIANA_TOP: IVec3 = IVec3::new(1729, 159, -1349);
        let config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        let p = SEAM_LIANA_TOP.xz();
        let region = Region::build(&config, Region::key(p.x, p.y));
        let woods = Woodland {
            config: &config,
            region: &region,
            origin: p.as_i64vec2(),
        };
        // The full traversal must preserve the existing deterministic root order.
        let roots: Vec<_> = woods.sites(1).map(|site| site.root).collect();
        assert!(
            !roots.is_empty()
                && roots.iter().all(|r| r.abs().max_element() > 2)
        );
        assert!(woods.obstructs(1, SEAM_LIANA_TOP.y - 3, SEAM_LIANA_TOP.y - 3));
        assert!(!woods.obstructs(
            1,
            SEAM_LIANA_TOP.y - 40,
            SEAM_LIANA_TOP.y - 40
        ));
        // A viable root within the two-cell setback wins even below any visible foliage.
        let root = Woodland {
            origin: woods.origin + roots[0].as_i64vec2() - I64Vec2::splat(2),
            ..woods
        };
        assert!(root.obstructs(1, 0, 0));
    }

    /// Bind each growth habit to the shipped log, leaves and frosted state.
    #[test]
    fn species_slots_resolve_their_own_materials() {
        let pack = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let registry = &*pack.blocks.0;
        let config: WorldgenConfig =
            serde_json::from_str(&pack.worldgen.0).unwrap();
        let palette = Palette::try_from((&config, registry)).unwrap();
        assert_eq!(Species::ALL.len(), config.blocks.woodland.len());
        for (index, &species) in Species::ALL.iter().enumerate() {
            assert_eq!(species as usize, index);
            let name = format!("{species:?}").to_lowercase();
            assert_eq!(species.name(), name);
            let material = &config.blocks.woodland[&name];
            let timber = palette[species];
            assert_eq!(registry.block_of(timber.log).name, material.log);
            assert_eq!(registry.block_of(timber.leaves).name, material.leaves);
            assert_eq!(registry.block_of(timber.frost).name, material.leaves);
            assert_eq!(
                registry.with_property(timber.leaves, "frosted", "true"),
                Some(timber.frost)
            );
            palette
                .logs
                .binary_search(&timber.log)
                .expect("each registered trunk must block later branches");
        }
    }

    /// Every occupied voxel must survive the cheap test before graph construction.
    #[test]
    fn root_filter_covers_wood_leaves_and_prop_roots() {
        let mut clipped = 0;
        for &species in Species::ALL {
            for i in 0..128_u64 {
                let seed = match i {
                    0 => 0,
                    1 => u64::MAX,
                    _ => i.wrapping_mul(0x9e37_79b1_85eb_ca87),
                };
                for crowding in [0., 0.5, 1.] {
                    let growth = Growth::new(species, seed, crowding);
                    let bound = growth.horizontal_bound();
                    if bound < TREE_REACH {
                        clipped += 1;
                    }
                    for branch in growth.grow() {
                        let (low, high) = branch.bounds();
                        let reach =
                            low.xz().abs().max(high.xz().abs()).max_element();
                        assert!(
                            reach <= bound && reach <= TREE_REACH,
                            "{species:?} seed={seed} reach={reach} bound={bound}"
                        );
                        assert!(high.y < crate::regional::TREE_HEADROOM);
                    }
                }
            }
        }
        assert!(clipped > 0);
    }

    /// Check the growth budget against mature and juvenile shapes, including
    /// detached crown candidates and the tall leaders of coastal redwoods.
    #[test]
    fn every_family_forks_within_the_declared_dependency_bound() {
        for &species in Species::ALL {
            for seed in [0, 1, u64::MAX, 55261, 7167, 65003] {
                let branches =
                    Growth::new(species, seed, (seed % 3) as f32 * 0.5).grow();
                assert!(branches.iter().filter(|b| b.end.y < 0.).count() >= 4);
                assert!(
                    branches.iter().filter(|b| b.leaf.x > 0.).count() >= 15
                );
                for &branch in &branches {
                    let (lo, hi) = branch.bounds();
                    assert!(
                        lo.x.min(lo.z) >= -TREE_REACH
                            && hi.x.max(hi.z) <= TREE_REACH,
                        "{species:?} {branch:?}"
                    );
                    assert!(hi.y < crate::regional::TREE_HEADROOM);
                    if branch.start.y > 0. && branch.end.y > 0. {
                        // Every fork begins on a different real wooden axis.
                        assert!(
                            branches.iter().any(|parent| {
                                if parent == &branch {
                                    return false;
                                }
                                let axis = parent.end - parent.start;
                                let d = branch.start - parent.start;
                                let t = (d.dot(axis) / axis.length_squared())
                                    .clamp(0., parent.woody);
                                (d - t * axis).length_squared() < 0.0001
                            }),
                            "{species:?} detached {branch:?}"
                        );
                    }
                }
            }
        }
    }

    /// A mature mangrove needs separated stilts under the crown. Each toe
    /// descends from a woody knee and extends well outside the main stem.
    #[test]
    fn mangrove_stilts_leave_open_archways() {
        for seed in [55_261, 65_003, u64::MAX] {
            let growth = Growth::new(Species::Mangrove, seed, 0.6);
            let radius = growth.dimensions().x;
            let branches = growth.grow();
            let mut stilts = 0;
            for toe in branches.iter().filter(|b| b.end.y < 0.) {
                assert!(toe.end.xz().length() > 3. * radius);
                assert!(toe.start.y > 3.);
                assert!(branches.iter().any(|arch| {
                    arch.end == toe.start
                        && arch.start.y > arch.end.y
                        && (arch.end - arch.start).xz().length() > 1.8 * radius
                }));
                stilts += 1;
            }
            assert!(stilts >= 5);
        }
    }

    /// Shift the reference volume half a chunk on all three axes. Its eight
    /// independently generated octants must reproduce every natural tree voxel.
    #[test]
    fn crowns_match_a_shifted_volume_across_horizontal_and_vertical_cuts() {
        check_crown_seams(65, IVec3::new(128, 192, -480), 0);
        // Center the shifted volume on the chunk boundary the liana chain crosses.
        let corner = voxel_chunk::ChunkPos::from_world(LIANA_TOP + IVec3::Y)
            .0
            .origin();
        check_crown_seams(20_261_128, corner, 4);
    }

    /// Check the whole volume, including the empty space around each crossing shoot.
    fn check_crown_seams(seed: i32, corner: IVec3, min_lianas: usize) {
        let rules = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let registry = rules.blocks.0.as_ref();
        let mut config: WorldgenConfig =
            serde_json::from_str(&rules.worldgen.0).unwrap();
        config.seed = seed;
        let ids = Palette::try_from((&config, registry)).unwrap();
        let region = Region::build(&config, Region::key(corner.x, corner.z));
        let origin = (corner.xz() - IVec2::splat(Chunk::SIZE)).as_i64vec2();
        let reference =
            Tile::build(&config, &region, &ids, origin + I64Vec2::splat(16))
                .slice(corner.y - 16, &ids, config.dirt_depth);
        let mut wood = 0;
        let mut leaves = 0;
        let mut lianas = 0;
        for dx in [0, 16] {
            for dz in [0, 16] {
                let tile = Tile::build(
                    &config,
                    &region,
                    &ids,
                    origin + I64Vec2::new(dx, dz) * 2,
                );
                for dy in [0, 16] {
                    let chunk = tile.slice(
                        corner.y - Chunk::SIZE + dy * 2,
                        &ids,
                        config.dirt_depth,
                    );
                    let offset = IVec3::new(dx as i32, dy, dz as i32);
                    for index in 0..4096 {
                        let p = IVec3::new(
                            index % 16,
                            (index / 16) % 16,
                            index / 256,
                        );
                        let local = |v: IVec3| {
                            let p = v.as_uvec3();
                            LocalPos::new(p.x, p.y, p.z)
                                .expect("octant is inside the tile")
                        };
                        let at = p + offset;
                        let expected = reference.get(local(at));
                        assert_eq!(
                            expected,
                            chunk.get(local(p + IVec3::splat(16) - offset)),
                            "{at:?}"
                        );
                        let kind = registry.block_of(expected).name.path();
                        wood += usize::from(kind.ends_with("_log"));
                        leaves += usize::from(kind.ends_with("_leaves"));
                        lianas += usize::from(expected == ids.liana);
                    }
                }
            }
        }
        assert!(
            wood > 100 && leaves > 500,
            "only {wood} wood and {leaves} leaves"
        );
        assert!(lianas >= min_lianas, "only {lianas} liana segments");
    }
}
