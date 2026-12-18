//! Ordered, independent habitat trials. The wavelength, patch threshold, base
//! fraction and density maxima follow Veloren's surface scatter model.
//! Signed world coordinates and the regional forest field belong to this world.
mod habitat;
// Surface clues are resolved only after ordinary vegetation and ruin surveys.
mod indicators;
mod rules;

use self::habitat::{Habitat, Niche};
use super::{
    field::{hash, unit},
    surface::Surface,
};
use crate::{WorldgenConfig, WorldgenError};
use glam::I64Vec2;
// The tile owns the final writes, while the survey and all outside probes are short-lived.
pub(super) use indicators::Indicators;
use noise::{NoiseFn, SuperSimplex};
use voxel_block::BlockId;

/// Outside a patch a species retains only a fraction of its local density.
#[derive(Clone, Copy)]
struct Patch {
    background: f32,
    wavelength: f64,
    threshold: f64,
}

/// Each chance combines a density ceiling with a normalized local habitat fit.
#[derive(Clone, Copy)]
struct Trial {
    channel: u8,
    peak: f32,
    niche: Niche,
}

/// Fixed species order. Channel numbers also locate each species' noise field.
#[derive(Clone, Copy)]
struct Rule<T> {
    species: T,
    trial: Trial,
    patch: Patch,
}

/// Bind the block to its own trial so the sampler needs neither a second
/// list in matching order nor a name lookup in the inner loop.
pub(super) struct Groundcover {
    land: Box<[Rule<BlockId>]>,
    water: Box<[Rule<BlockId>]>,
    field: SuperSimplex,
}

impl Groundcover {
    /// Resolve every species once, in the original first-success order.
    pub(super) fn bind(
        seed: i32,
        resolve: impl Fn(&str) -> Result<BlockId, WorldgenError>,
    ) -> Result<Self, WorldgenError> {
        let bind = |rule: &Rule<&str>| -> Result<_, WorldgenError> {
            Ok(Rule {
                species: resolve(rule.species)?,
                trial: rule.trial,
                patch: rule.patch,
            })
        };
        Ok(Self {
            land: rules::LAND.iter().map(bind).collect::<Result<_, _>>()?,
            water: rules::WATER.iter().map(bind).collect::<Result<_, _>>()?,
            field: SuperSimplex::new(seed.cast_unsigned().wrapping_add(1)),
        })
    }

    /// Submerged decorations are overlays and do not connect to neighboring states.
    pub(super) fn land_states(&self) -> impl Iterator<Item = BlockId> + '_ {
        self.land.iter().map(|rule| rule.species)
    }

    /// Reject impossible rolls before taking roots or sampling continuous noise.
    pub fn sample(
        &self,
        config: &WorldgenConfig,
        point: I64Vec2,
        surface: Surface,
    ) -> Option<BlockId> {
        config.blocks.flora.as_ref()?;
        let rules = if surface.terrain.water.is_some() {
            &self.water
        } else {
            &self.land
        };
        let habitat = Habitat::builder()
            .surface(&surface)
            .point(point)
            .config(config)
            .build();
        for rule in rules {
            let Trial {
                channel,
                peak,
                niche,
            } = rule.trial;
            if !habitat.permits(niche) {
                continue;
            }
            let roll = unit(hash(config.seed, point, 256 + u64::from(channel)));
            if roll >= peak {
                continue;
            }
            let density = peak * habitat.affinity(niche);
            if roll >= density {
                continue;
            }
            let patch = rule.patch;
            if roll < density * patch.background {
                return Some(rule.species);
            }
            // Keep both signed coordinates in f64 through lattice selection.
            let uv =
                point.as_dvec2() / patch.wavelength + f64::from(channel) * 43.;
            if self.field.get(uv.to_array()).abs() > patch.threshold {
                return Some(rule.species);
            }
        }
        None
    }
}
