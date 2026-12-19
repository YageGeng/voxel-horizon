//! Substrate, climate and river constraints for a single surface column.
use super::super::{profile::Cover, surface::Surface};
use crate::{WaterBody, WorldgenConfig};
use glam::I64Vec2;
use std::cell::OnceCell;
use typed_builder::TypedBuilder;

/// Matched surfaces only. Snow flowers have a wider temperature range than
/// woodland flowers and dry grasses compete with one another on hot, dry soil.
#[derive(Clone, Copy)]
pub(super) enum Niche {
    Blue,
    Pink,
    Purple,
    Red,
    Yellow,
    Cotton,
    Flax,
    Berry,
    Leaf,
    Jungle,
    Fern,
    JungleFern,
    Blueberry,
    Short,
    Medium,
    Long,
    SnowGrass,
    RedGrass,
    Cold,
    Savanna,
    Desert,
    Bank,
    DeepGrass,
    Seagrass,
    Coast,
    TemperateWeed,
    TropicalWeed,
    Algae,
    GiantKelp,
    BullKelp,
    Riverbed,
}

/// Share a stand density among the few species that pass their initial roll.
#[derive(TypedBuilder)]
pub(super) struct Habitat<'a> {
    pub(super) surface: &'a Surface,
    pub(super) point: I64Vec2,
    pub(super) config: &'a WorldgenConfig,
    #[builder(default, setter(skip))]
    trees: OnceCell<f32>,
}

impl Habitat<'_> {
    /// Match the actual regional substrate before evaluating the climate.
    /// Reeds keep the same shallow-water niche when gravel replaces river sand.
    pub(super) fn permits(&self, niche: Niche) -> bool {
        let surface = self.surface;
        let sea = self.config.sea_level;
        if let Some((body, level)) = surface.terrain.water {
            if !matches!(
                surface.cover,
                Cover::Sand | Cover::Gravel | Cover::Meadow
            ) {
                return false;
            }
            let depth = level - surface.terrain.ground;
            return match niche {
                Niche::Riverbed => body == WaterBody::River && depth == 1,
                Niche::DeepGrass => depth > 15,
                // Only a marine bed can support seaweed. River channels
                // entering the ocean may already be below mean sea level.
                _ if body != WaterBody::Ocean
                    || sea.is_none_or(|s| level > s) =>
                {
                    false
                },
                Niche::Seagrass => true,
                Niche::Coast => depth < 3,
                Niche::TemperateWeed | Niche::TropicalWeed => depth > 4,
                Niche::Algae => depth > 5,
                Niche::GiantKelp => depth > 24,
                Niche::BullKelp => depth > 12,
                _ => false,
            };
        }
        match surface.cover {
            Cover::Meadow => !matches!(niche, Niche::SnowGrass),
            Cover::Snow => matches!(
                niche,
                Niche::Purple | Niche::Red | Niche::Yellow | Niche::SnowGrass
            ),
            Cover::Mud => matches!(niche, Niche::Cotton),
            _ => false,
        }
    }

    /// The eighth root gives a broad optimum but vanishes at the edge of the band.
    pub(super) fn affinity(&self, niche: Niche) -> f32 {
        let surface = self.surface;
        let sea = self.config.sea_level;
        let trees = || {
            *self
                .trees
                .get_or_init(|| surface.tree_density(self.config, self.point))
        };
        let close = |value: f32, center: f32, span: f32| {
            (1. - (value - center).abs() / span)
                .max(0.)
                .sqrt()
                .sqrt()
                .sqrt()
        };
        let heat = |center, span| close(surface.temperature, center, span);
        let wet = |center, span| close(surface.moisture, center, span);
        let altitude = surface.terrain.ground as f32;
        let elevation = |mid: f32, half: f32| {
            (1. - ((altitude - mid) / half).powi(2)).max(0.)
        };
        match niche {
            Niche::Blue => heat(-0.4, 0.7).min(wet(0.75, 0.4)) * trees(),
            Niche::Pink => heat(0., 0.7).min(wet(0.75, 0.4)) * trees(),
            Niche::Purple | Niche::Red | Niche::Yellow => {
                let center = match niche {
                    Niche::Purple => -0.4,
                    Niche::Red => 0.4,
                    _ => 0.,
                };
                let warmth = heat(center, 0.7).max(heat(-0.8, 0.7));
                warmth.min(wet(0.75, 0.4).max(wet(0.5, 0.5))) * trees()
            },
            Niche::Cotton => {
                heat(0.4, 0.7).min(wet(0.75, 0.4))
                    * trees()
                    // Revision 14: absolute center remapped, half-width scaled by k=0.6.
                    * elevation(44.6, 300.)
            },
            Niche::Flax => {
                heat(-0.4, 0.7).min(wet(0.5, 0.4))
                    * trees()
                    * elevation(404.6, 240.)
            },
            Niche::Berry => heat(0.3, 0.4).min(wet(0.75, 0.5)),
            Niche::Leaf => heat(0.3, 0.4).min(wet(0.75, 0.3)),
            Niche::Jungle => heat(0.3, 0.4).min(wet(0.75, 0.4)),
            Niche::Fern => heat(0.3, 0.4).min(wet(0.5, 0.5)),
            Niche::JungleFern | Niche::RedGrass => {
                heat(0.3, 0.4).min(wet(0.75, 0.4)) * trees()
            },
            Niche::Blueberry => heat(-0.4, 0.5).min(wet(0.5, 0.5)),
            Niche::Short => heat(0.2, 0.75).min(wet(0.75, 0.4)),
            Niche::Medium => heat(0.2, 0.6).min(wet(0.75, 0.4)),
            Niche::Long => heat(0.3, 0.35).min(wet(0.75, 0.3)),
            Niche::Cold | Niche::SnowGrass => heat(-1., 0.4).min(wet(0.5, 0.5)),
            Niche::Savanna => {
                let grassland = heat(1., 0.4) * wet(0.2, 0.25);
                let desert = heat(1., 0.25) * wet(0., 0.1);
                (grassland - 5. * desert).max(0.)
            },
            Niche::Desert => heat(0.8, 0.25).min(wet(0., 0.2)),
            Niche::Bank | Niche::Riverbed => {
                let Some(sea) = sea else { return 0. };
                // Reuse the regional channel's normalized bank instead of
                // searching adjacent columns for the closest running water.
                // Revision 14: the 12-block inland ramp scaled by k=0.6.
                let inland = ((altitude - sea as f32) / 7.2).clamp(0., 1.);
                let climate = match niche {
                    Niche::Bank => wet(0.75, 0.9),
                    _ => heat(0.2, 0.6).min(wet(0.75, 0.4)),
                };
                climate * surface.bank * inland
            },
            Niche::DeepGrass | Niche::Coast | Niche::Algae => 1.,
            Niche::Seagrass | Niche::TemperateWeed | Niche::GiantKelp => {
                heat(-0.4, 0.8)
            },
            Niche::TropicalWeed => heat(1., 0.95),
            Niche::BullKelp => heat(-0.4, 0.7),
        }
    }
}
