//! Downscale the erosion lattice into continuous slopes, rivers, climate and soil.
use super::{
    SITE_SPACING,
    climate::Climate,
    erosion::{BASIN_SIDE, BASIN_STEP, Grid, Node, Region, STEP},
    field::{Band, Geology, noise},
    landform::Hillside,
    profile::{BiomeProfile, Cover, Ground},
};
use crate::{Biome, TerrainSurface, WaterBody, WorldgenConfig};
use glam::{I64Vec2, Vec2};
use typed_builder::TypedBuilder;
use voxel_chunk::{Chunk, ChunkPos};

/// One aligned lattice of land classifications per worker. Water and
/// shorelines are still resolved at each point, including the shared edge.
pub(super) struct LandSites<const SIDE: usize> {
    origin: I64Vec2,
    cells: [[Option<Biome>; SIDE]; SIDE],
}

impl<const SIDE: usize> LandSites<SIDE> {
    /// The origin must be a lattice point even for tiles west or north of zero.
    pub(super) fn new(origin: I64Vec2) -> Self {
        debug_assert_eq!(
            origin.rem_euclid(I64Vec2::splat(SITE_SPACING)),
            I64Vec2::ZERO
        );
        Self {
            origin,
            cells: [[None; SIDE]; SIDE],
        }
    }

    /// Index by the unjittered anchor, never the coordinates of the probe.
    #[expect(
        clippy::indexing_slicing,
        reason = "Aligned tiles include every candidate anchor."
    )]
    pub(super) fn slot(&mut self, anchor: I64Vec2) -> &mut Option<Biome> {
        let local = (anchor - self.origin) / SITE_SPACING;
        debug_assert!(
            local.min_element() >= 0 && local.max_element() < SIDE as i64
        );
        &mut self.cells[local.y.cast_unsigned() as usize]
            [local.x.cast_unsigned() as usize]
    }
}

/// A block column keeps only data needed by material and ecology passes.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub(crate) struct Surface {
    pub(crate) terrain: TerrainSurface,
    pub(crate) biome: Biome,
    pub(super) cover: Cover,
    pub(super) profile: &'static BiomeProfile,
    pub(super) moisture: f32,
    pub(super) temperature: f32,
    /// Proximity to a channel, shared with climate classification.
    pub(super) bank: f32,
}

impl Surface {
    /// The same woodland field drives root placement and the understory.
    pub(super) fn tree_density(
        self,
        config: &WorldgenConfig,
        point: I64Vec2,
    ) -> f32 {
        let stand = noise(config.seed, point.as_dvec2() / 82., 82);
        ((1.03 + stand * 1.28)
            * self.profile.trees
            * (0.76 + 0.4 * self.moisture)
            * (config.tree_chance * 50.))
            .clamp(0., 1.)
    }
}

#[derive(TypedBuilder)]
struct Channel {
    bank: f32,
    width: f32,
    level: f32,
    grade: f32,
}

/// The coarse spill plane and its continuous footprint in the fine terrain.
#[derive(Clone, Copy)]
struct BasinLake {
    level: f32,
    support: f32,
}

impl BasinLake {
    /// The same contour must delimit the source water and the soil retaining it.
    const SHORE: f32 = 0.08;

    /// Blend a low valley into the shore, leaving a shallow sill where a lower channel crosses.
    fn retain(self, ground: f32, channel: Option<&Channel>) -> f32 {
        let level = self.level.floor();
        if level < 1. || ground >= level || self.support >= Self::SHORE * 2. {
            return ground;
        }
        // Cut a narrower downhill ramp through the rim for the simulation to run down.
        // The rest of the shore rises above the water, including on the dry side.
        let outlet = channel.is_some_and(|c| c.bank <= 0. && c.level < level);
        let crest = if outlet { level - 0.5 } else { level + 1. };
        let foot = if outlet { Self::SHORE * 0.8 } else { 0. };
        let weight = Band(foot, Self::SHORE).weight(self.support)
            * (1. - Band(Self::SHORE, Self::SHORE * 2.).weight(self.support));
        ground + (crest - ground).max(0.) * weight
    }
}

impl Channel {
    // Even the wettest straight chain of lattice nodes should remain ordinary
    // hillside runoff. A visible stream needs inflow from multiple branches.
    const HEADWATER: f32 = 54.;
    const TRUNK: f32 = 22.;
    const BANK: f32 = 6.;
    const MAX_RADIUS: f32 = 5.;
    // A fourth-order stencil only sees segments within one lattice interval.
    const WARP: f32 = STEP as f32 - Self::MAX_RADIUS - Self::BANK;

    /// Project onto downhill segments so the same channel enters both sides of a region edge.
    fn nearest<const SPACING: i32>(
        nodes: &[[Node; 4]; 4],
        p: Vec2,
    ) -> Option<Self> {
        let trunk = SPACING == BASIN_STEP;
        let threshold = if trunk { Self::TRUNK } else { Self::HEADWATER };
        let mut best = None;
        let mut distance = SPACING as f32;
        for (z, row) in nodes.iter().enumerate() {
            for (x, node) in row.iter().enumerate() {
                if node.flux < threshold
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
                    (delta - node.direction * along).length() * SPACING as f32;
                // Scale width by the square root of drainage area. Keep the
                // widest channel, flood plain and warp inside the stencil.
                let width = if trunk {
                    (5. + node.flux.sqrt() * 0.95).min(24.)
                } else {
                    (node.flux.sqrt() * 0.31).min(Self::MAX_RADIUS)
                };
                let bank = lateral - width;
                if bank < distance
                    && bank < (if trunk { 64. } else { Self::BANK })
                {
                    distance = bank;
                    best = Some(
                        Self::builder()
                            .bank(bank)
                            .width(width)
                            .level(node.water - along * node.drop)
                            // A dry bank can meet water one cell upstream on a steep bend.
                            .grade(
                                node.drop
                                    / (SPACING as f32
                                        * node.direction.length()),
                            )
                            .build(),
                    );
                }
            }
        }
        best
    }

    /// Fade excavation into the surrounding valley without letting fine noise dam the river.
    fn carve(&self, altitude: f32, wet: bool) -> f32 {
        let t = (self.bank / self.width.max(Self::BANK)).clamp(0., 1.);
        let bed = self.level
            - (1. + 0.42 * self.width)
                * (-self.bank / self.width).clamp(0., 1.);
        let terrain = bed + (altitude - bed) * t * t * (3. - 2. * t);
        // A bend can expose the bank to a diagonal upstream cell. Protect that one
        // cell (including its corners) only where the river drops at least a block
        // across a bank width. Keep gentler floodplains and the channel bed unchanged.
        if wet
            && self.level > 0.
            && self.grade * Self::BANK >= 1.
            && self.bank > 0.
            && self.bank <= std::f32::consts::SQRT_2
        {
            terrain.max((self.level + self.grade.min(1.)).floor())
        } else {
            terrain
        }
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

impl Grid<BASIN_SIDE, BASIN_STEP> {
    /// Warp the whole catchment in world space, including confluences and lake shores.
    /// A pond carries a spill altitude and a blending weight for its surrounding slopes.
    fn drainage(
        config: &WorldgenConfig,
        point: I64Vec2,
        nodes: &[[Node; 4]; 4],
        p: Vec2,
    ) -> (Option<Channel>, Option<BasinLake>) {
        let filled = |n: &Node| n.altitude > 0. && n.water - n.altitude > 0.8;
        if !nodes
            .iter()
            .flatten()
            .any(|n| n.flux >= Channel::TRUNK || filled(n))
        {
            return (None, None);
        }
        let world = point.as_dvec2();
        let warp = Vec2::new(
            noise(config.seed, world / 194., 46),
            noise(config.seed, world / 167., 47),
        )
        .clamp(Vec2::NEG_ONE, Vec2::ONE);
        let p = p + warp * (21. / BASIN_STEP as f32);
        let reach = Channel::nearest::<BASIN_STEP>(nodes, p);
        // Interpolating all water heights would mix dry mountain peaks into the
        // lake. Use only submerged sites, with compact support inside the stencil.
        let mut support = 0.;
        let mut spill = 0.;
        for (z, row) in nodes.iter().enumerate() {
            for (x, n) in row.iter().enumerate() {
                if filled(n) {
                    let d = p - Vec2::new(x as f32 - 1., z as f32 - 1.);
                    let w = (1. - d.length_squared()).max(0.).powi(2);
                    spill += w * n.water;
                    support += w;
                }
            }
        }
        // Keep the continuous weight outside the waterline for the retaining bank.
        let lake = (support > 0.).then(|| BasinLake {
            level: spill / support,
            support,
        });
        (reach, lake)
    }

    /// Add the coarse displacement to the full resolution relief, preserving local
    /// peaks. Only the valley floor is constrained to meet the main river's spill level.
    pub(super) fn shape_bedrock(
        &self,
        config: &WorldgenConfig,
        point: I64Vec2,
        rock: &mut Geology,
    ) {
        let (nodes, p) = self.stencil(point);
        rock.altitude += interpolate(
            nodes.map(|row| interpolate(row.map(|n| n.displacement), p.x)),
            p.y,
        );
        let (reach, lake) = Self::drainage(config, point, &nodes, p);
        if let Some(lake) = lake {
            // Retain the coarse depression through the local solve. Varying
            // residual detail leaves islands and coves above a flat spill plane.
            let bed = interpolate(
                nodes.map(|row| interpolate(row.map(|n| n.altitude), p.x)),
                p.y,
            );
            let factor = 0.86 * Band(0., 0.42).weight(lake.support);
            rock.altitude += (bed - rock.altitude) * factor;
            rock.uplift *= 1. - factor;
        }
        if let Some(trunk) = reach {
            let valley = 1. - Band(0., 64.).weight(trunk.bank);
            // Valley floors rise 0.096 per block from the bank: revision 13's 0.16 at the
            // 0.6 above-ground scale, so walls keep their slope relative to the lowered hills.
            let floor = trunk.level + trunk.bank.max(0.) * 0.096;
            rock.altitude += (floor - rock.altitude) * valley;
            rock.uplift *= 1. - valley;
        }
    }

    /// Keep main channels open and filled depressions level after the fine solve.
    fn surface_water(
        &self,
        config: &WorldgenConfig,
        point: I64Vec2,
    ) -> (Option<Channel>, Option<BasinLake>) {
        let (nodes, p) = self.stencil(point);
        let (reach, pond) = Self::drainage(config, point, &nodes, p);
        // The surface pass needs the bank even just beyond the last lake column.
        (reach.filter(|r| r.bank < r.width), pond)
    }
}

impl TerrainSurface {
    /// Resolve the highest water surface and clamp only at the engine's vertical limits.
    fn resolve(
        sea_level: Option<i32>,
        terrain: f32,
        lake: Option<f32>,
        channel: Option<&Channel>,
    ) -> Self {
        let sea = sea_level.unwrap_or(WorldgenConfig::DRY_DATUM);
        let mut ground = terrain.floor() as i32;
        let mut water = None;
        if sea_level.is_some() {
            if terrain < 0. {
                water = Some((WaterBody::Ocean, 0));
            }
            // Use the final bed for containment, including notches carved after erosion.
            if let Some(lake) = lake
                && lake >= 1.
                && terrain < lake.floor()
            {
                water = Some((WaterBody::Lake, lake.floor() as i32));
            }
            if let Some(river) = channel
                && river.bank <= 0.
                && river.level > 0.
                // A raised spillway interrupts the source bed until the lower reach.
                && terrain <= river.level
                && water
                    .is_none_or(|(_, level)| level < river.level.floor() as i32)
            {
                let level = river.level.floor() as i32;
                ground = ground.min(level - 1);
                water = Some((WaterBody::River, level));
            }
        }
        let bottom = ChunkPos::MIN_Y * Chunk::SIZE;
        // Reserve room for crowns on land below the natural ceiling.
        let top = crate::NATURAL_TOP - super::TREE_HEADROOM;
        let ground = sea.saturating_add(ground).clamp(bottom, top);
        let water = water
            .map(|(kind, y)| {
                (
                    kind,
                    sea.saturating_add(y).clamp(bottom, crate::NATURAL_TOP - 1),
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

    /// Resolve terrain and climate together so shore, channel and bank rules agree.
    pub(super) fn sample(
        &self,
        config: &WorldgenConfig,
        world: I64Vec2,
    ) -> (TerrainSurface, Climate) {
        let (nodes, p) = self.local.stencil(world);
        let sample = |field: fn(Node) -> f32| {
            interpolate(nodes.map(|row| interpolate(row.map(field), p.x)), p.y)
        };
        let height = sample(|n| n.altitude);
        let local_water = sample(|n| n.water);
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
        let stream = Channel::nearest::<STEP>(&nodes, p + bend);
        let (trunk, pond) = self.basin.surface_water(config, world);
        // Keep the flat lake inside its catchment; the same contour shapes its bank below.
        let basin = pond
            .filter(|p| p.support > BasinLake::SHORE)
            .map(|p| p.level);
        let water = basin.map_or(local_water, |level| level.max(local_water));
        // Preserve the trunk at junctions. An incoming stream meets its bank
        // without replacing the wide bed with the tributary's narrower one.
        let channel = match (trunk, stream) {
            (Some(main), Some(side))
                if main.bank > 0. && side.bank < main.bank =>
            {
                Some(side)
            },
            (Some(main), _) => Some(main),
            (None, side) => side,
        };
        // Resolve post-erosion ledges before cutting the river. The water
        // plane and every submerged point remain governed by the drainage grid.
        let slope = Self::grade(&nodes, p);
        let mut hillside = Hillside {
            height,
            slope,
            hardness: hard,
        };
        hillside.weather(config, coord, water);
        // Packs without water still carve valleys, but have no wet banks or retaining rims.
        let wet = config.sea_level.is_some();
        let terrain = channel
            .as_ref()
            .map_or(hillside.height, |river| river.carve(hillside.height, wet));
        // The lower channel can cut through the coarse lake after erosion. Restore
        // its bank before deciding where the procedural sources actually fit.
        let terrain = pond
            .filter(|_| wet)
            .map_or(terrain, |p| p.retain(terrain, channel.as_ref()));
        // Only the local solve needs a depth threshold to distinguish a sink from
        // ordinary runoff. A known basin still fills depressions in the weathered shore.
        let lake = if local_water - height > 0.6 {
            Some(water)
        } else {
            basin
        };
        let surface = TerrainSurface::resolve(
            config.sea_level,
            terrain,
            lake,
            channel.as_ref(),
        );
        let climate_coord = coord * f64::from(config.biome_frequency);
        let warmth =
            noise(config.seed, climate_coord + glam::DVec2::new(2.7, 8.2), 40);
        // Revision 14 divides the lapse rate by k=0.6 so compressed peaks stay as cold.
        let temperature =
            warmth * 1.12 + 0.15 - (terrain.max(0.) * (0.0016 / 0.6));
        let moisture = (config.humidity(coord)
            + sample(|n| n.flux).min(14.) * 0.016
            - (temperature - 0.43).max(0.) * 0.62)
            .clamp(0., 1.);
        let bank = if wet {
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
            .face_slope(hillside.slope)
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
        let cliff = climate.face_slope > 0.88 + climate.hardness * 0.55;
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
        // Override sand only after the cliff and water decisions. Dry banks,
        // lakes, reefs and ocean floors retain their original habitat.
        let cover = if config.geology.is_some()
            && cover == Cover::Sand
            && (biome == Biome::Beach
                || matches!(surface.water, Some((WaterBody::River, _))))
        {
            Cover::Gravel
        } else {
            cover
        };
        Surface::builder()
            .terrain(surface)
            .cover(cover)
            .biome(biome)
            .profile(profile)
            .moisture(climate.moisture)
            .temperature(climate.temperature)
            .bank(climate.bank)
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
