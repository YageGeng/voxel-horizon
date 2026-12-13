//! Climate-dependent plant communities, cave floors and mineral deposits.
use super::{
    field::{hash, noise},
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
        if distribution == Scatter::Bare {
            return BlockId::AIR;
        }
        // Reserve the first 18 per thousand for starter resources in all dry habitats.
        if chance < 18 {
            return choose(&ids.loose, bits >> 24);
        }
        // Explicit, non-overlapping buckets preserve the aggregate placement rate. In badlands,
        // the 37 extra decorations split into 26 scree rolls and 11 dead bushes.
        match (distribution, chance) {
            (Scatter::Badlands, 18..=28) | (Scatter::Desert, 34..=44) => {
                return ids.dead_bush;
            },
            (Scatter::Badlands, 29..=54) | (Scatter::Scree, 18..=54) => {
                return choose(&ids.scree, bits >> 16);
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

    /// Carve winding linked corridors along a warped field contour at a varying depth.
    pub(super) fn cave(
        self,
        config: &WorldgenConfig,
        p: I64Vec2,
        ids: &Palette,
    ) -> Option<Cave> {
        let q = p.as_dvec2() * f64::from(config.cave_frequency);
        let distance = noise(config.seed, q * 0.42, 71).abs();
        let width = config.cave_threshold * 1.5;
        if distance >= width {
            return None;
        }
        let floor_limit = ChunkPos::MIN_Y * Chunk::SIZE + 1;
        let ceiling = self
            .terrain
            .ground
            .saturating_sub(config.cave_min_depth.max(2));
        let altitude = config.sea_level.unwrap_or(0) as f32;
        let center = (altitude - 38.
            + (self.terrain.ground as f32 - altitude) * 0.31
            + noise(config.seed, q * 0.18, 72) * 48.)
            as i32;
        let radius = ((1. - distance / width).sqrt()
            * (7. + noise(config.seed, q * 0.12, 73) * 4.))
            as i32;
        let floor = (center - radius).max(floor_limit);
        let roof = (center + radius).min(ceiling);
        if roof <= floor + 2 {
            return None;
        }
        // Ore clusters are exposed on cave floors. Skip the full underground
        // voxel scan and keep each mineral's placement stable under reordering.
        let feature = config
            .ores
            .iter()
            .zip(&ids.ores)
            .find_map(|(rule, &id)| {
                if !(rule.min_y..=rule.max_y).contains(&(floor + 1)) {
                    return None;
                }
                let salt = rule.salt.map_or_else(
                    || {
                        rule.block.path().bytes().fold(0_u64, |h, b| {
                            h.wrapping_mul(31) + u64::from(b)
                        })
                    },
                    u64::from,
                );
                let draw =
                    (hash(config.seed, p, salt) >> 40) as f32 / 16_777_216.;
                // Exposed mineral deposits favor arid scarps and bare mountain rock.
                (draw < rule.chance * self.profile.richness).then_some(id)
            })
            .unwrap_or_else(|| {
                if hash(config.seed, p, 76) % 100 == 3 {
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
