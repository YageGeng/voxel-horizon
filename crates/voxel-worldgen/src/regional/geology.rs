//! Coordinate-addressed rock provinces and layers cut by the eroded terrain.
use super::{
    erosion::{Node, Region},
    field::{Geology, hash, noise},
};
use crate::{GeologyConfig, Rock, WorldgenConfig};
use glam::{I64Vec2, Vec2};
use std::collections::BTreeMap;
use typed_builder::TypedBuilder;

/// Absolute layer interfaces for a column. Terrain and water can cut across either one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Layers {
    pub smooth: i32,
    pub cuts: [i32; 2],
    pub rocks: [Rock; 3],
}

impl Layers {
    /// Keep deep cuts below the world floor, even when a custom datum approaches i32::MIN.
    fn new(smooth: i32, [top, middle]: [i32; 2], rocks: [Rock; 3]) -> Self {
        let first = smooth.saturating_sub(top);
        Self {
            smooth,
            cuts: [first, first.saturating_sub(middle)],
            rocks,
        }
    }

    /// The block at each interface already belongs to the layer beneath it.
    pub(super) fn rock_at(&self, y: i32) -> Rock {
        let [top, middle, bottom] = self.rocks;
        if y > self.cuts[0] {
            top
        } else if y > self.cuts[1] {
            middle
        } else {
            bottom
        }
    }
}

/// Only the site, classified sequence and thickness bias survive the initial field sample.
#[derive(Clone, Copy)]
struct Province {
    site: I64Vec2,
    rocks: [Rock; 3],
    basin: bool,
}

impl GeologyConfig {
    /// Give each lattice cell one stable site, even when its region has never been built.
    fn site(&self, seed: i32, q: I64Vec2) -> I64Vec2 {
        let width = i64::from(self.province_size);
        let jitter = i64::from(self.site_jitter);
        let shift = |channel| {
            let bits = hash(seed, q, channel);
            (bits % (2 * jitter + 1).cast_unsigned()) as i64 - jitter
        };
        q * width
            + I64Vec2::splat(width / 2)
            + I64Vec2::new(shift(800), shift(801))
    }

    /// Classify the uneroded field in priority order. Its altitude is already relative to sea.
    fn sequence(&self, field: Geology) -> ([Rock; 3], bool) {
        // Revision 14: relative altitude thresholds scaled by k=0.6 (90 -> 54, 8 -> 4.8).
        if field.uplift >= 0.55 && field.altitude >= 54. {
            let [hard, soft] = self.mountain;
            (if field.hardness >= 0.50 { hard } else { soft }, false)
        } else if field.hardness >= 0.72 && field.altitude >= 4.8 {
            let [dry, wet] = self.craton;
            (if field.rain < 1. { dry } else { wet }, false)
        } else {
            let [dry, wet, temperate] = self.basin;
            let rocks = if field.rain < 0.84 {
                dry
            } else if field.rain >= 1.10 {
                wet
            } else {
                temperate
            };
            (rocks, true)
        }
    }
}

/// One tile or probe operation shares the region and a private cache of province sites.
#[derive(TypedBuilder)]
pub(super) struct Stratigraphy<'a> {
    config: &'a WorldgenConfig,
    region: &'a Region,
    #[builder(default, setter(skip))]
    sites: BTreeMap<(i64, i64), Province>,
    // Neighboring columns usually have the same warped owner. Avoid nine
    // cache lookups per column while still sharing anchors across owners.
    #[builder(default, setter(skip))]
    active: Option<(I64Vec2, [Province; 9])>,
}

impl<'a> From<(&'a WorldgenConfig, &'a Region)> for Stratigraphy<'a> {
    /// Defer site allocation so single-rock packs only borrow the existing terrain solve.
    fn from((config, region): (&'a WorldgenConfig, &'a Region)) -> Self {
        Self::builder().config(config).region(region).build()
    }
}

impl Stratigraphy<'_> {
    /// Warp the query before finding its cell, including across signed province boundaries.
    fn nearest(&mut self, p: I64Vec2, geology: &GeologyConfig) -> Province {
        let config = self.config;
        let width = i64::from(geology.province_size);
        let warp = |channel| {
            let n =
                noise(config.seed, p.as_dvec2() / 96., channel).clamp(-1., 1.);
            (f64::from(geology.border_warp) * f64::from(n)).round() as i64
        };
        let target = p + I64Vec2::new(warp(802), warp(803));
        let cell = target.div_euclid(I64Vec2::splat(width));
        // A quarter-cell jitter bounds the winner to this 3x3 neighborhood.
        // Retain sites on a cell transition, replacing just the active neighborhood.
        if self.active.as_ref().is_some_and(|(q, _)| *q != cell) {
            self.active = None;
        }
        let (_, sites) = self.active.get_or_insert_with(|| {
            let sites = std::array::from_fn(|i| {
                let q = cell + I64Vec2::new(i as i64 % 3, i as i64 / 3)
                    - I64Vec2::ONE;
                *self.sites.entry((q.y, q.x)).or_insert_with(|| {
                    let site = geology.site(config.seed, q);
                    let (rocks, basin) = geology
                        .sequence(Geology::sample(config, site.as_dvec2()));
                    Province { site, rocks, basin }
                })
            });
            (cell, sites)
        });
        // min_by_key keeps the first tie in (Z, X) order. Widen just the
        // square because a losing site can be more than sqrt(i64::MAX) away.
        *sites
            .iter()
            .min_by_key(|province| {
                let delta = target - province.site;
                i128::from(delta.x).pow(2) + i128::from(delta.y).pow(2)
            })
            .expect("nine province sites")
    }

    /// Filter the four inner nodes with separable [1,2,1] weights, then interpolate X before Z.
    fn filtered(nodes: &[[Node; 4]; 4], phase: Vec2) -> f32 {
        // Pair the two horizontal windows so all four nodes share one 4x4 stencil.
        let [a, b, c, d] = nodes.each_ref().map(|[a, b, c, d]| {
            Vec2::new(
                a.altitude + 2. * b.altitude + c.altitude,
                b.altitude + 2. * c.altitude + d.altitude,
            )
        });
        let row = |pair: Vec2| (pair.x + (pair.y - pair.x) * phase.x) / 16.;
        let lo = row(a + 2. * b + c);
        let hi = row(b + 2. * c + d);
        lo + (hi - lo) * phase.y
    }

    /// Read the broad eroded reference plane without consulting surface water or neighboring tiles.
    pub(super) fn smooth(&self, p: I64Vec2) -> i32 {
        let (nodes, phase) = self.region.basin.stencil(p);
        let sea = self.config.datum();
        (Self::filtered(&nodes, phase) + sea as f32).floor() as i32
    }

    /// Sample two independent thickness fields at the original, unwarped column.
    pub(super) fn layers(&mut self, p: I64Vec2) -> Option<Layers> {
        let geology = self.config.geology.as_ref()?;
        let province = self.nearest(p, geology);
        let thickness =
            |[low, high]: [i32; 2], scale: f64, channel, bias: f32| {
                let value =
                    noise(self.config.seed, p.as_dvec2() / scale, channel);
                let weight = (0.5 + 0.8 * value + bias).clamp(0., 1.);
                low + ((high - low) as f32 * weight).round() as i32
            };
        let bias = if province.basin { 0.20 } else { 0. };
        let top = thickness(geology.top_thickness, 192., 804, bias);
        let middle = thickness(geology.middle_thickness, 320., 805, 0.);
        Some(Layers::new(self.smooth(p), [top, middle], province.rocks))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rock::*, WorldgenConfig};

    /// Exercise the actual shipped province tables without compiling a block catalog.
    fn settings() -> WorldgenConfig {
        serde_json::from_str(include_str!(
            "../../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap()
    }

    /// Mountain precedence, relative altitude and all rain thresholds control the entire column.
    #[test]
    fn geology_provinces_and_cuts() {
        let config = settings();
        let geology = config.geology.as_ref().unwrap();
        for (uplift, altitude, hardness, rain, rocks, basin) in [
            (0.55, 54., 0.50, 1., [Basalt, Gneiss, Granite], false),
            (0.65, 60., 0.72, 1.1, [Basalt, Gneiss, Granite], false),
            (0.55, 54., 0.49, 0.8, [Andesite, Slate, Granite], false),
            (0.55, 53., 0.72, 0.99, [Gneiss, Granite, Granite], false),
            (0.54, 54., 0.72, 1., [Marble, Granite, Granite], false),
            (0.1, 4.8, 0.72, 1., [Marble, Granite, Granite], false),
            (0.1, 4.7, 0.72, 0.83, [Sandstone, Gneiss, Granite], true),
            (0.1, 4.8, 0.71, 1.10, [Shale, Slate, Granite], true),
            (0.1, 0., 0.8, 0.84, [Limestone, Marble, Granite], true),
        ] {
            let field = Geology::builder()
                .uplift(uplift)
                .altitude(altitude)
                .hardness(hardness)
                .rain(rain)
                .conductance(1.)
                .build();
            assert_eq!(geology.sequence(field), (rocks, basin));
        }
        let layers = Layers::new(330, [38, 60], geology.mountain[0]);
        assert_eq!(layers.cuts, [292, 232]);
        assert_eq!(
            [304, 293, 292, 233, 232].map(|y| layers.rock_at(y)),
            [Basalt, Basalt, Gneiss, Gneiss, Granite]
        );
    }

    /// Check the analytical filter independently before comparing separate erosion solutions.
    #[test]
    fn geology_shared_stencil() {
        let node = Node::builder()
            .altitude(-2.5)
            .water(400.)
            .hardness(0.)
            .displacement(0.)
            .direction(Vec2::ZERO)
            .flux(0.)
            .drop(0.)
            .build();
        let phase = Vec2::new(0.25, 0.75);
        let mut nodes = [[node; 4]; 4];
        // The linear ramp passes through (1.25, 1.75) unchanged.
        assert_eq!(Stratigraphy::filtered(&nodes, phase), -2.5);
        for (z, row) in nodes.iter_mut().enumerate() {
            for (x, cell) in row.iter_mut().enumerate() {
                cell.altitude = (4 * x + 8 * z) as f32;
            }
        }
        assert_eq!(Stratigraphy::filtered(&nodes, phase), 19.);
        // A 256-high impulse contributes 64, 32, 32 and 16 to the enclosing nodes.
        for cell in nodes.iter_mut().flatten() {
            cell.altitude = 0.;
        }
        nodes[1][1].altitude = 256.;
        assert_eq!(Stratigraphy::filtered(&nodes, phase), 35.);

        let config = settings();
        for edge in [-512, 512] {
            let q = edge / 512;
            let a = Region::build(&config, (q - 1, q - 1));
            let b = Region::build(&config, (q, q));
            let mut left = Stratigraphy::from((&config, &a));
            let mut right = Stratigraphy::from((&config, &b));
            for x in [-32, -1, 0, 1, 32] {
                for z in [-32, -1, 0, 1, 32] {
                    let p =
                        I64Vec2::splat(i64::from(edge)) + I64Vec2::new(x, z);
                    assert_eq!(
                        left.layers(p).unwrap(),
                        right.layers(p).unwrap(),
                        "{p}"
                    );
                }
            }
        }
    }

    /// Equal distances choose the smaller Z cell before X, including at negative seams.
    #[test]
    fn geology_site_ties_and_signed_limits() {
        let mut config = settings();
        config.seed = 9207;
        let region = Region::build(&config, (0, 0));
        let mut sampler = Stratigraphy::from((&config, &region));
        let geology = config.geology.as_ref().unwrap();
        // At zero both warps vanish. Sites (188,-129) and (-136,183) are each 51985 away squared.
        // At (3,3), the (-1,+1) warp changes the winner. Leave the cached
        // neighborhood twice and revisit the original tie to catch stale sites.
        for ((x, z), (sx, sz)) in [
            ((0, 0), (188, -129)),
            ((3, 3), (-136, 183)),
            ((-1446, -1284), (-1395, -1109)),
            ((512, -512), (560, -560)),
            ((0, 0), (188, -129)),
        ] {
            let site = sampler.nearest(I64Vec2::new(x, z), geology).site;
            assert_eq!(site, I64Vec2::new(sx, sz), "at {x},{z}");
        }
        let geology = config.geology.as_mut().unwrap();
        geology.site_jitter = 0;
        geology.border_warp = 0;
        let mut sampler = Stratigraphy::from((&config, &region));
        let geology = config.geology.as_ref().unwrap();
        assert_eq!(
            sampler.nearest(I64Vec2::new(-320, 160), geology).site,
            I64Vec2::new(-480, 160)
        );
        // Even a valid province this wide can put a losing candidate beyond i64 squared distance.
        config.geology.as_mut().unwrap().province_size = i32::MAX - 1;
        let geology = config.geology.as_ref().unwrap();
        let mut sampler = Stratigraphy::from((&config, &region));
        let p = I64Vec2::new(i32::MIN.into(), i32::MAX.into());
        assert_eq!(
            sampler.nearest(p, geology).site,
            I64Vec2::new(-3221225469, 3221225469)
        );
    }

    /// A flat submerged basin isolates floor rounding, the basin bias and half-step thicknesses.
    #[test]
    fn geology_thickness_rounding_and_sea_datum() {
        let mut config = settings();
        config.mountain_frequency = 0.;
        config.biome_frequency = 0.;
        config.height_spline = vec![[0., -1.5]];
        let geology = config.geology.as_mut().unwrap();
        geology.top_thickness = [20, 25];
        geology.middle_thickness = [40, 41];
        let region = Region::build(&config, (0, 0));
        let p = I64Vec2::ZERO;
        // All gradient fields vanish at the origin. 0.7 * 5 and 0.5 * 1 round up.
        let layers = Stratigraphy::from((&config, &region)).layers(p).unwrap();
        // The smoothed surface sits floor(-1.5) = 2 blocks below the shipped sea datum.
        let smooth = config.sea_level.unwrap() - 2;
        assert_eq!(layers.smooth, smooth);
        assert_eq!(layers.cuts, [smooth - 24, smooth - 24 - 41]);
        assert_eq!(layers.rocks, [Limestone, Marble, Granite]);
        config.sea_level = None;
        // A dry pack measures the same surface from the dry datum.
        assert_eq!(
            Stratigraphy::from((&config, &region)).smooth(p),
            WorldgenConfig::DRY_DATUM - 2
        );
    }
}
