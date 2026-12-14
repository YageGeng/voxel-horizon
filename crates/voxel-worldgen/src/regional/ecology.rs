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
        seed: i32,
        p: I64Vec2,
        ids: &Palette,
    ) -> BlockId {
        let bits = hash(seed, p, 60);
        let chance = bits % 1000;
        let distribution = self.profile.scatter;
        // Water always remains fluid. Only underwater decoration roles can occupy it.
        if let Some((_, level)) = self.terrain.water {
            return match distribution {
                Scatter::Reef if chance < 250 => choose(&ids.reef, bits >> 16),
                Scatter::Bare => BlockId::AIR,
                _ if level - self.terrain.ground <= 28 && chance < 45 => {
                    choose(&ids.aquatic, bits >> 16)
                },
                _ => BlockId::AIR,
            };
        }
        // Reserve 1.8% bare ground across the dry-land plant distributions.
        if distribution == Scatter::Bare || chance < 18 {
            return BlockId::AIR;
        }
        match (distribution, chance) {
            (Scatter::Badlands, 18..=28) | (Scatter::Desert, 34..=44) => {
                return ids.dead_bush;
            },
            (Scatter::Desert, 18..=33) => return ids.cactus,
            (Scatter::Beach, 18..=51) => return choose(&ids.beach, bits >> 16),
            _ => {},
        }
        if !matches!(self.cover, Cover::Meadow | Cover::Mud) {
            return BlockId::AIR;
        }
        match distribution {
            Scatter::Boreal if chance < 135 => {
                return choose(&ids.boreal, bits >> 16);
            },
            Scatter::Dry if chance < 285 => {
                return choose(&ids.dry, bits >> 16);
            },
            Scatter::Jungle if chance < 415 => {
                return choose(&ids.jungle, bits >> 16);
            },
            Scatter::Wet if chance < 285 => {
                return choose(&ids.wet, bits >> 16);
            },
            Scatter::Reeds if chance < 120 => return ids.reed,
            Scatter::Flowers if chance < 110 => {
                return choose(&ids.flowers, bits >> 16);
            },
            _ => {},
        }
        let cover = noise(seed, p.as_dvec2() * 0.039, 62);
        if chance < 35 && cover > 0.0 {
            choose(&ids.flowers, bits >> 16)
        } else if chance < 70 && self.moisture > 0.53 {
            choose(&ids.shrubs, bits >> 16)
        } else if (chance as f32) < 220. + cover * 210. {
            choose(&ids.grasses, bits >> 16)
        } else {
            BlockId::AIR
        }
    }

    /// Compute the three possible intersections before merging overlapping tunnels.
    fn passages(
        self,
        config: &WorldgenConfig,
        p: I64Vec2,
    ) -> [Option<(i32, i32)>; 3] {
        let floor_limit = ChunkPos::MIN_Y * Chunk::SIZE + 1;
        let ceiling = self
            .terrain
            .ground
            .saturating_sub(config.cave_min_depth.max(2));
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

    /// The high bits must influence selection for groups whose length is not a power of two.
    #[test]
    fn selection_reduces_the_entire_seed() {
        let ids = [BlockId(1), BlockId(2), BlockId(3)];
        assert_eq!(choose(&ids, 1u64 << 32), BlockId(2));
        assert_eq!(choose(&ids, (1u64 << 32) + 1), BlockId(3));
    }
}
