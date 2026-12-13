//! Downscale the erosion lattice into continuous slopes, rivers, climate and soil.
use super::{
    climate::Climate,
    erosion::{Node, Region, STEP},
    field::noise,
    profile::{BiomeProfile, Cover, Ground},
};
use crate::{Biome, BiomeColors, TerrainSurface, WaterBody, WorldgenConfig};
use glam::{I64Vec2, Vec2, Vec3};
use typed_builder::TypedBuilder;
use voxel_chunk::{Chunk, ChunkPos};

/// A block column keeps only data needed by material and ecology passes.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub(crate) struct Surface {
    pub(crate) terrain: TerrainSurface,
    pub(crate) biome: Biome,
    pub(super) cover: Cover,
    pub(super) color: [u8; 3],
    pub(super) rock: [u8; 3],
    pub(super) profile: &'static BiomeProfile,
    pub(super) moisture: f32,
    #[builder(default)]
    pub(crate) colors: Option<BiomeColors>,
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

    /// Use identical interpolation for a point probe, a neighboring tree root and a loaded tile.
    pub(super) fn surface(
        &self,
        config: &WorldgenConfig,
        world: I64Vec2,
    ) -> Surface {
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
        let ruggedness = (height / 240.).clamp(0., 1.);
        let terrain =
            height + (variation + 0.28 * ripple) * (2.7 + 12. * ruggedness);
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
        let (biome, colors) = Climate::builder()
            .temperature(temperature)
            .moisture(moisture)
            .altitude(terrain)
            .hardness(hard)
            .slope(slope)
            .bank(bank)
            .build()
            .resolve(config, world, surface);
        let profile = BiomeProfile::get(biome);
        let rock = Vec3::new(93., 103., 129.)
            .lerp(Vec3::new(154., 131., 109.), hard)
            + Vec3::splat(variation * 12.);
        let cliff = slope > 0.88 + hard * 0.55;
        let sand =
            Vec3::new(191., 164., 111.).lerp(Vec3::new(226., 205., 152.), hard);
        let grass = colors.map_or_else(
            || {
                Vec3::new(188., 164., 76.)
                    .lerp(Vec3::new(51., 134., 74.), moisture)
            },
            |c| Vec3::from_array(c.grass.map(f32::from)),
        );
        // Cliffs override soft soil, but retain exposed red strata and ice on steep slopes.
        let (cover, base) = match profile.ground {
            Ground::RedRock => (
                Cover::RedRock,
                Vec3::new(180., 89., 49.)
                    .lerp(Vec3::new(223., 145., 73.), hard),
            ),
            Ground::Ice => (Cover::Ice, Vec3::new(170., 211., 233.)),
            Ground::Rock => (Cover::Cliff, rock),
            _ if cliff => (Cover::Cliff, rock),
            Ground::Snow => (Cover::Snow, Vec3::new(217., 231., 250.)),
            Ground::Sand => (Cover::Sand, sand),
            Ground::Seabed => (Cover::Cliff, rock * 0.76),
            Ground::Mud => (Cover::Mud, Vec3::new(99., 95., 55.)),
            Ground::Bank if surface.water.is_some() => {
                (Cover::Sand, sand * 0.86)
            },
            Ground::Bank | Ground::Grass => (Cover::Meadow, grass),
        };
        let rgb = |v: Vec3| {
            v.clamp(Vec3::ZERO, Vec3::splat(255.))
                .as_uvec3()
                .to_array()
                .map(|c| c as u8)
        };
        Surface::builder()
            .terrain(surface)
            .cover(cover)
            .biome(biome)
            .profile(profile)
            .moisture(moisture)
            .colors(colors)
            .rock(rgb(rock))
            .color(rgb(base + Vec3::splat(variation * 18. + ripple * 7.)))
            .build()
    }
}
