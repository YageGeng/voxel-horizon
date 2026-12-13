//! Downscale the erosion lattice into continuous slopes, rivers, climate and soil.
use super::{
    climate::Climate,
    erosion::{Node, Region, STEP},
    field::noise,
    landform,
    profile::{BiomeProfile, Cover, Ground},
};
use crate::{Biome, TerrainSurface, WaterBody, WorldgenConfig};
use glam::{I64Vec2, Vec2};
use typed_builder::TypedBuilder;
use voxel_chunk::{Chunk, ChunkPos};

/// A block column keeps only data needed by material and ecology passes.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub(crate) struct Surface {
    pub(crate) terrain: TerrainSurface,
    pub(crate) biome: Biome,
    pub(super) cover: Cover,
    pub(super) profile: &'static BiomeProfile,
    pub(super) moisture: f32,
}

struct Channel {
    bank: f32,
    width: f32,
    level: f32,
}

impl Channel {
    // Even the wettest straight chain of lattice nodes should remain ordinary
    // hillside runoff. A visible stream needs inflow from multiple branches.
    const HEADWATER: f32 = 54.;
    const BANK: f32 = 6.;
    const MAX_RADIUS: f32 = 5.;
    // A fourth-order stencil only sees segments within one lattice interval.
    const WARP: f32 = STEP as f32 - Self::MAX_RADIUS - Self::BANK;

    /// Project onto downhill segments so the same channel enters both sides of a region edge.
    fn nearest(nodes: &[[Node; 4]; 4], p: Vec2) -> Option<Self> {
        let mut best = None;
        let mut distance = STEP as f32;
        for (z, row) in nodes.iter().enumerate() {
            for (x, node) in row.iter().enumerate() {
                if node.flux < Self::HEADWATER
                    || node.direction == Vec2::ZERO
                    || node.altitude < 0.
                {
                    continue;
                }
                let delta = p - Vec2::new(x as f32 - 1., z as f32 - 1.);
                let along = (delta.dot(node.direction)
                    / node.direction.length_squared())
                .clamp(0., 1.);
                let lateral =
                    (delta - node.direction * along).length() * STEP as f32;
                let width = (node.flux.sqrt() * 0.31).min(Self::MAX_RADIUS);
                let bank = lateral - width;
                if bank < distance && bank < Self::BANK {
                    distance = bank;
                    best = Some(Self {
                        bank,
                        width,
                        level: node.water - along * node.drop,
                    });
                }
            }
        }
        best
    }

    /// Fade excavation into the surrounding valley without letting fine noise dam the river.
    fn carve(&self, altitude: f32) -> f32 {
        let t = (self.bank / Self::BANK).clamp(0., 1.);
        let bed = self.level
            - (1. + 0.42 * self.width)
                * (-self.bank / self.width).clamp(0., 1.);
        bed + (altitude - bed) * t * t * (3. - 2. * t)
    }
}

/// Limit endpoint derivatives to prevent a cubic from inventing pits or overtopping a ridge.
fn interpolate([a, b, c, d]: [f32; 4], t: f32) -> f32 {
    let slope = |u: f32, v: f32| {
        if u * v <= 0. {
            0.
        } else {
            2. * u * v / (u + v)
        }
    };
    let m = slope(b - a, c - b);
    let n = slope(c - b, d - c);
    b + t * (m + t * (3. * (c - b) - 2. * m - n + t * (m + n - 2. * (c - b))))
}

impl TerrainSurface {
    /// Resolve the highest water surface and clamp only at the engine's vertical limits.
    fn resolve(
        sea_level: Option<i32>,
        terrain: f32,
        height: f32,
        lake: f32,
        channel: Option<&Channel>,
    ) -> Self {
        let sea = sea_level.unwrap_or(0);
        let mut ground = terrain.floor() as i32;
        let mut water = None;
        if sea_level.is_some() {
            if terrain < 0. {
                water = Some((WaterBody::Ocean, 0));
            }
            if lake > 0. && lake - height > 0.6 && terrain < lake.floor() {
                water = Some((WaterBody::Lake, lake.floor() as i32));
            }
            if let Some(river) = channel
                && river.bank <= 0.
                && river.level > 0.
                && water
                    .is_none_or(|(_, level)| level < river.level.floor() as i32)
            {
                let level = river.level.floor() as i32;
                ground = ground.min(level - 1);
                water = Some((WaterBody::River, level));
            }
        }
        let bottom = ChunkPos::MIN_Y * Chunk::SIZE;
        // Reserve room for crowns on land. Water itself can reach the last layer.
        let top = ChunkPos::MAX_Y * Chunk::SIZE - 32;
        let ground = sea.saturating_add(ground).clamp(bottom, top);
        let water = water
            .map(|(kind, y)| {
                (
                    kind,
                    sea.saturating_add(y)
                        .clamp(bottom, ChunkPos::MAX_Y * Chunk::SIZE - 1),
                )
            })
            .filter(|(_, y)| *y > ground);
        Self { ground, water }
    }
}

impl Region {
    /// Central differences at each vertex agree in every adjacent cell.
    #[expect(
        clippy::indexing_slicing,
        reason = "The four interior vertices have a one-node halo in both directions."
    )]
    fn grade(nodes: &[[Node; 4]; 4], p: Vec2) -> f32 {
        let gradient = |x: usize, z: usize| {
            Vec2::new(
                nodes[z][x + 1].altitude - nodes[z][x - 1].altitude,
                nodes[z + 1][x].altitude - nodes[z - 1][x].altitude,
            )
        };
        let row = |z| gradient(1, z).lerp(gradient(2, z), p.x);
        row(1).lerp(row(2), p.y).length() / (2. * STEP as f32)
    }

    /// Single-point probes and tree roots use the same land sites as a whole tile.
    pub(super) fn surface(
        &self,
        config: &WorldgenConfig,
        world: I64Vec2,
    ) -> Surface {
        // A standalone probe needs only one slot. Tile generation supplies a shared grid.
        let mut site = None;
        self.surface_with(config, world, |_| &mut site)
    }

    /// A site can straddle the coast. Resolve its dry habitat independently of
    /// the water in the anchor cell so a neighboring shore never becomes ocean.
    fn land_biome(&self, config: &WorldgenConfig, anchor: I64Vec2) -> Biome {
        let (mut terrain, climate) = self.sample(config, anchor);
        terrain.water = None;
        climate.resolve(config, anchor, terrain)
    }

    /// Preserve physical shoreline, channel and height detail at block resolution.
    fn sample(
        &self,
        config: &WorldgenConfig,
        world: I64Vec2,
    ) -> (TerrainSurface, Climate) {
        let (nodes, p) = self.stencil(world);
        let sample = |field: fn(Node) -> f32| {
            interpolate(nodes.map(|row| interpolate(row.map(field), p.x)), p.y)
        };
        let height = sample(|n| n.altitude);
        let lake = sample(|n| n.water);
        let hard = sample(|n| n.hardness);
        let coord = world.as_dvec2();
        // Warp the sample, not the segment endpoints. Adjacent reaches retain
        // their shared junctions and tributaries are free of grid-aligned runs.
        let bend = Vec2::new(
            noise(config.seed, coord / 57., 31),
            noise(config.seed, coord / 67., 32),
        )
        .clamp(Vec2::NEG_ONE, Vec2::ONE)
            * (Channel::WARP / STEP as f32);
        let channel = Channel::nearest(&nodes, p + bend);
        let detail = coord * f64::from(config.detail_frequency);
        let variation = noise(config.seed, detail, 35);
        let ripple = noise(config.seed, detail * 3.4, 36);
        // Apply the post-erosion amplitudes before the river cuts its channel.
        let terrain = height
            + (variation + 0.28 * ripple) * landform::detail_scale(height);
        let terrain = channel
            .as_ref()
            .map_or(terrain, |river| river.carve(terrain));
        let surface = TerrainSurface::resolve(
            config.sea_level,
            terrain,
            height,
            lake,
            channel.as_ref(),
        );
        let climate = coord * f64::from(config.biome_frequency);
        let warmth =
            noise(config.seed, climate + glam::DVec2::new(2.7, 8.2), 40);
        let temperature = warmth * 1.12 + 0.15 - (terrain.max(0.) * 0.0016);
        let moisture = (0.44
            + noise(config.seed, climate * 1.43, 41) * 0.61
            + sample(|n| n.flux).min(14.) * 0.016
            - (temperature - 0.43).max(0.) * 0.62)
            .clamp(0., 1.);
        let slope = Self::grade(&nodes, p);
        let bank = if config.sea_level.is_some() {
            channel.as_ref().map_or(0., |r| {
                (1. - r.bank.max(0.) / Channel::BANK).clamp(0., 1.)
            })
        } else {
            0.
        };
        let climate = Climate::builder()
            .temperature(temperature)
            .moisture(moisture)
            .altitude(terrain)
            .hardness(hard)
            .slope(slope)
            .bank(bank)
            .build();
        (surface, climate)
    }

    /// Resolve land once per site, but never move a river, lake or shore to a site center.
    pub(super) fn surface_with<'a>(
        &self,
        config: &WorldgenConfig,
        world: I64Vec2,
        site: impl FnOnce(I64Vec2) -> &'a mut Option<Biome>,
    ) -> Surface {
        let (surface, climate) = self.sample(config, world);
        let biome = if surface.water.is_some() {
            climate.resolve(config, world, surface)
        } else {
            let anchor = Climate::land_site(config.seed, world);
            // Check the tile cache first. Spawn probes often land on the anchor
            // itself and can skip a second interpolation and channel search.
            *site(anchor).get_or_insert_with(|| {
                if anchor == world {
                    climate.resolve(config, world, surface)
                } else {
                    self.land_biome(config, anchor)
                }
            })
        };
        let profile = BiomeProfile::get(biome);
        // Height noise and hardness choose geometry and materials only. The renderer
        // owns the biome palette and each block's fixed material color.
        let cliff = climate.slope > 0.88 + climate.hardness * 0.55;
        let cover = match profile.ground {
            Ground::RedRock => Cover::RedRock,
            Ground::Ice => Cover::Ice,
            Ground::Rock | Ground::Seabed => Cover::Cliff,
            _ if cliff => Cover::Cliff,
            Ground::Snow => Cover::Snow,
            Ground::Sand => Cover::Sand,
            Ground::Mud => Cover::Mud,
            Ground::Bank if surface.water.is_some() => Cover::Sand,
            Ground::Bank | Ground::Grass => Cover::Meadow,
        };
        Surface::builder()
            .terrain(surface)
            .cover(cover)
            .biome(biome)
            .profile(profile)
            .moisture(climate.moisture)
            .build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An anchor and the neighboring probes must agree even when the anchor fills the cache first.
    #[test]
    fn dry_anchor_reuses_its_site_across_adjacent_columns() {
        let mut config: WorldgenConfig = serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        config.sea_level = None;
        let region = Region::build(&config, (0, 0));
        let anchor = I64Vec2::splat(16);
        let neighbor = anchor + I64Vec2::ONE;
        let mut site = None;
        let sample = region.surface_with(&config, anchor, |_| &mut site);
        assert_eq!(site, Some(region.land_biome(&config, anchor)));
        assert_eq!(site, Some(sample.biome));
        let next = region.surface_with(&config, neighbor, |key| {
            assert_eq!(key, anchor);
            &mut site
        });
        assert_eq!(next, region.surface(&config, neighbor));
    }
}
