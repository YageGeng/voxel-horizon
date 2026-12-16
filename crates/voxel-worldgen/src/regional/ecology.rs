//! Climate-dependent plant communities, cave floors and mineral deposits.
use super::{
    field::{hash, noise, unit},
    palette::Palette,
    profile::{Cover, Scatter},
    surface::Surface,
};
use crate::WorldgenConfig;
use glam::I64Vec2;
use voxel_block::BlockId;
use voxel_chunk::{Chunk, ChunkPos};

// The roof itself is solid. Surface structures rely on this bound even in shallow packs.
pub(super) const MIN_CAVE_ROOF_DEPTH: i32 = 2;

/// One continuous tunnel under the surface, with a mineral or mushroom on its floor.
pub(super) struct Cave {
    pub floor: i32,
    pub roof: i32,
    pub feature: BlockId,
}

/// Reduce in u64 before narrowing so 32-bit and 64-bit hosts choose identical variants.
fn choose(states: &[BlockId], bits: u64) -> BlockId {
    states
        .get((bits % states.len() as u64) as usize)
        .copied()
        .expect("nonempty palette")
}

impl Surface {
    /// Use smooth patches for habitat density and full-coordinate hashes for individual plants.
    pub(super) fn scatter(
        self,
        config: &WorldgenConfig,
        p: I64Vec2,
        ids: &Palette,
    ) -> BlockId {
        let bits = hash(config.seed, p, 60);
        let chance = bits % 1000;
        let distribution = self.profile.scatter;
        // Water always remains fluid. Only underwater decoration roles can occupy it.
        if self.terrain.water.is_some() {
            if distribution == Scatter::Bare {
                return BlockId::AIR;
            }
            if let Some(plant) = ids.plants.sample(config, p, self) {
                return plant;
            }
            return match distribution {
                Scatter::Reef if chance < 250 => choose(&ids.reef, bits >> 16),
                _ => BlockId::AIR,
            };
        }
        // Preserve existing dry-land and shoreline roles without excluding
        // the first 18 rolls of unrelated, independently seeded plants.
        match (distribution, chance) {
            (Scatter::Bare, _) => return BlockId::AIR,
            (Scatter::Badlands, 18..=28) | (Scatter::Desert, 34..=44) => {
                return ids.dead_bush;
            },
            (Scatter::Desert, 18..=33) => return ids.cactus,
            (Scatter::Beach, 18..=51) => return choose(&ids.beach, bits >> 16),
            _ => {},
        }
        if !matches!(self.cover, Cover::Meadow | Cover::Mud | Cover::Snow) {
            return BlockId::AIR;
        }
        if let Some(plant) = ids.plants.sample(config, p, self) {
            return plant;
        }
        match distribution {
            Scatter::Wet if (18..196).contains(&chance) => {
                choose(&ids.wet, bits >> 16)
            },
            _ => BlockId::AIR,
        }
    }

    /// Compute the three possible intersections before merging overlapping tunnels.
    fn passages(
        self,
        config: &WorldgenConfig,
        p: I64Vec2,
    ) -> [Option<(i32, i32)>; 3] {
        let floor_limit = ChunkPos::MIN_Y * Chunk::SIZE + 1;
        // Clamp every span before merging so even the highest merged roof respects the limit.
        let depth = config.cave_min_depth.max(MIN_CAVE_ROOF_DEPTH);
        let ceiling = self.terrain.ground.saturating_sub(depth);
        if config.cave_threshold == 0. || ceiling <= floor_limit + 2 {
            return [None, None, None];
        }
        let q = p.as_dvec2() * f64::from(config.cave_frequency);
        let altitude = config.sea_level.unwrap_or(0) as f32;
        let above = self.terrain.ground as f32 - altitude;
        // Center below sea level, relief coupling, wavelength multiplier, radius, noise channel.
        let width = config.cave_threshold * 1.5;
        [
            (38., 0.31, 0.42, 7., 71),
            (91., 0.13, 0.28, 10., 117),
            (161., 0.04, 0.21, 13., 121),
        ]
        .map(|(depth, coupling, f, size, channel)| {
            let distance = noise(config.seed, q * f, channel).abs();
            if distance >= width {
                return None;
            }
            let vertical = noise(config.seed, q * (f * 0.43), channel + 1);
            let center =
                (altitude - depth + above * coupling + vertical * 52.) as i32;
            let radius = ((1. - (distance / width).powi(2)).sqrt()
                * (size + noise(config.seed, q * 0.12, channel + 2) * 4.))
                as i32;
            let floor = center.saturating_sub(radius).max(floor_limit);
            let roof = center.saturating_add(radius).min(ceiling);
            (roof.saturating_sub(floor) > 2).then_some((floor, roof))
        })
    }

    /// Intersect three independently warped tunnel networks with one column. Long,
    /// deep passages ignore most surface relief. Upper galleries follow the hills.
    pub(super) fn caves(
        self,
        config: &WorldgenConfig,
        p: I64Vec2,
        ids: &Palette,
    ) -> [Option<Cave>; 3] {
        let mut spans = self.passages(config, p);
        // Merge intersections before placing features so minerals never float
        // where another passage has removed their floor.
        spans.sort_unstable();
        let mut spans = spans.into_iter().flatten().peekable();
        std::array::from_fn(|_| {
            let (floor, mut roof) = spans.next()?;
            while let Some((_, top)) = spans.next_if(|&(base, _)| base < roof) {
                roof = roof.max(top);
            }
            let site = hash(config.seed, p, u64::from(floor.cast_unsigned()));
            // Ore clusters are exposed on cave floors. Skip the full underground
            // voxel scan and keep each mineral's placement stable under reordering.
            let feature = ids
                .ores
                .iter()
                .find_map(|ore| {
                    if !ore.heights.contains(&(floor + 1)) {
                        return None;
                    }
                    let draw = unit(hash(config.seed, p, ore.salt ^ site));
                    (draw < ore.chance * self.profile.richness)
                        .then_some(ore.state)
                })
                .unwrap_or({
                    if site % 100 == 3 {
                        ids.mushroom
                    } else {
                        BlockId::AIR
                    }
                });
            Some(Cave {
                floor,
                roof,
                feature,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regional::profile::BiomeProfile;
    use crate::{Biome, TerrainSurface};
    use std::collections::BTreeMap;
    use std::path::Path;
    use voxel_assets::ContentRules;

    /// A uniform test slope isolates plant competition from changes to erosion or biome sites.
    fn slope(
        biome: Biome,
        cover: Cover,
        temperature: f32,
        moisture: f32,
    ) -> Surface {
        Surface::builder()
            .terrain(TerrainSurface {
                ground: 96,
                water: None,
            })
            .biome(biome)
            .profile(BiomeProfile::get(biome))
            .cover(cover)
            .temperature(temperature)
            .bank(0.)
            .moisture(moisture)
            .build()
    }

    /// Replacing the per-species habitat tests with a common grass lottery fails
    /// in all three places, even when the overall vegetation count looks plausible.
    #[test]
    fn wild_plants_follow_snow_moisture_and_temperature() {
        let pack = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let config: WorldgenConfig =
            serde_json::from_str(&pack.worldgen.0).unwrap();
        let registry = pack.blocks.0.as_ref();
        let ids = Palette::try_from((&config, registry)).unwrap();
        let sample = |site: Surface| {
            let mut counts = BTreeMap::new();
            for z in -256..256 {
                for x in -256..256 {
                    let id = site.scatter(&config, I64Vec2::new(x, z), &ids);
                    if let Some(name) = registry.property(id, "source_sprite") {
                        *counts.entry(name).or_insert(0usize) += 1;
                    }
                }
            }
            counts
        };
        let snow = sample(slope(Biome::Snowy, Cover::Snow, -0.91, 0.55));
        assert!(
            snow.contains_key("ShortGrass") && snow.contains_key("LongGrass"),
            "{snow:?}"
        );
        assert!(snow.keys().all(|name| matches!(
            *name,
            "ShortGrass"
                | "LongGrass"
                | "YellowFlower"
                | "RedFlower"
                | "PurpleFlower"
        )));
        let dry = sample(slope(Biome::Savanna, Cover::Meadow, 1., 0.2));
        for name in ["SavannaGrass", "TallSavannaGrass", "RedSavannaGrass"] {
            assert!(dry.contains_key(name), "{dry:?}");
        }
        assert!(!dry.contains_key("MediumGrass"));
        let wet = sample(slope(Biome::Forest, Cover::Meadow, 0.18, 0.75));
        for name in [
            "ShortGrass",
            "MediumGrass",
            "LongGrass",
            "PinkFlower",
            "WhiteFlower",
            "YellowFlower",
            "Sunflower",
        ] {
            assert!(wet.contains_key(name), "{wet:?}");
        }
        assert!(!wet.contains_key("TallSavannaGrass"));
        assert!(wet["ShortGrass"] > wet["LongGrass"]);
    }

    /// Flowers form contiguous patches of one species, including across chunk seams.
    #[test]
    fn meadow_flowers_cluster_across_negative_chunk_boundaries() {
        let pack = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let config: WorldgenConfig =
            serde_json::from_str(&pack.worldgen.0).unwrap();
        let registry = pack.blocks.0.as_ref();
        let ids = Palette::try_from((&config, registry)).unwrap();
        let site = slope(Biome::Forest, Cover::Meadow, 0., 0.75);
        let mut positions = Vec::new();
        for z in -512..512 {
            for x in -512..512 {
                let p = I64Vec2::new(x, z);
                let id = site.scatter(&config, p, &ids);
                if registry.property(id, "source_sprite") == Some("PinkFlower")
                {
                    positions.push(p);
                }
            }
        }
        assert!(
            positions.len() > 40,
            "only {} pink flowers",
            positions.len()
        );
        let mut neighbors = 0;
        let mut across = 0;
        for &p in positions.iter().rev() {
            for dx in -6..=6 {
                for dz in -6..=6 {
                    let q = p + I64Vec2::new(dx, dz);
                    let id = site.scatter(&config, q, &ids);
                    if q == p {
                        assert_eq!(
                            registry.property(id, "source_sprite"),
                            Some("PinkFlower")
                        );
                    } else if registry.property(id, "source_sprite")
                        == Some("PinkFlower")
                    {
                        neighbors += 1;
                        across += usize::from(
                            p.x.div_euclid(32) != q.x.div_euclid(32),
                        );
                    }
                }
            }
        }
        assert!(
            neighbors > positions.len(),
            "{neighbors} near {} flowers",
            positions.len()
        );
        assert!(across > 0);
    }

    /// This generator uses sand for submerged banks and grass for dry banks.
    /// A submerged reed should reach the air above the first cell of water.
    #[test]
    fn reeds_straddle_the_river_edge_and_avoid_deep_water() {
        let pack = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let config: WorldgenConfig =
            serde_json::from_str(&pack.worldgen.0).unwrap();
        let registry = pack.blocks.0.as_ref();
        let ids = Palette::try_from((&config, registry)).unwrap();
        let reeds = |cover, depth, bank| {
            let mut site = slope(Biome::RiverValley, cover, 0.2, 0.75);
            site.bank = bank;
            let level = config.sea_level.unwrap() + 70;
            site.terrain.ground = level - depth;
            site.terrain.water =
                (depth > 0).then_some((crate::WaterBody::River, level));
            (-32..32).any(|x| {
                (-32..32).any(|z| {
                    let id = site.scatter(&config, I64Vec2::new(x, z), &ids);
                    registry.property(id, "source_sprite") == Some("Reed")
                })
            })
        };
        assert!(reeds(Cover::Meadow, 0, 1.));
        assert!(reeds(Cover::Sand, 1, 1.));
        assert!(!reeds(Cover::Sand, 3, 1.));
        assert!(!reeds(Cover::Cliff, 1, 1.));
        assert!(!reeds(Cover::Meadow, 0, 0.));
    }

    /// Deep blue grass and coastal seagrass are separate trials, not two equally
    /// likely choices in the same pool. Neither grows on a rocky bottom.
    #[test]
    fn sea_grasses_follow_the_water_column_and_substrate() {
        let pack = ContentRules::load_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content"),
        )
        .unwrap();
        let config: WorldgenConfig =
            serde_json::from_str(&pack.worldgen.0).unwrap();
        let registry = pack.blocks.0.as_ref();
        let ids = Palette::try_from((&config, registry)).unwrap();
        let sample = |cover, depth| {
            let mut site = slope(Biome::ShallowOcean, cover, 0.7, 0.8);
            let level = config.sea_level.unwrap();
            site.terrain.water = Some((crate::WaterBody::Ocean, level));
            site.terrain.ground = level - depth;
            let mut counts = [0; 3];
            for z in -256..256 {
                for x in -256..256 {
                    let id = site.scatter(&config, I64Vec2::new(x, z), &ids);
                    match registry.property(id, "source_sprite") {
                        Some("GrassBlue") => counts[0] += 1,
                        Some("Seagrass") => counts[1] += 1,
                        Some("SeaweedTropical") => counts[2] += 1,
                        Some("SeaweedTemperate") => panic!("warm reef"),
                        _ => {},
                    }
                }
            }
            counts
        };
        assert!(matches!(sample(Cover::Sand, 2), [0, n, 0] if n > 0));
        assert_eq!(sample(Cover::Sand, 3), [0; 3]);
        assert_eq!(sample(Cover::Sand, 4), [0; 3]);
        assert!(matches!(sample(Cover::Sand, 5), [0, 0, n] if n > 0));
        let [deep, coast, tropical] = sample(Cover::Sand, 16);
        assert!(deep > 0 && coast == 0 && tropical > 0);
        assert_eq!(sample(Cover::Cliff, 2), [0; 3]);
    }

    /// The high bits must influence selection for groups whose length is not a power of two.
    #[test]
    fn selection_reduces_the_entire_seed() {
        let ids = [BlockId(1), BlockId(2), BlockId(3)];
        assert_eq!(choose(&ids, 1u64 << 32), BlockId(2));
        assert_eq!(choose(&ids, (1u64 << 32) + 1), BlockId(3));
    }
}
