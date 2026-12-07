//! Vanilla fluid levels: how much water a state holds and how high it stands.

use glam::{IVec3, Vec3};

use crate::Face;

/// The `level` property of a fluid state, as in vanilla `LiquidBlock.LEVEL`: 0 is a source,
/// 1 to 7 hold less fluid the higher they are, and 8 or more is falling fluid.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FluidLevel(u8);

impl FluidLevel {
    /// A source block, the default state of every fluid.
    pub const SOURCE: Self = Self(0);
    /// Falling fluid, which always holds a full amount.
    pub const FALLING: Self = Self(8);
    /// Number of values the `level` property must declare, `0` to `15` in order.
    pub const VALUES: u8 = 16;
    /// Amount held by a source or falling fluid; flowing fluid holds less.
    pub const FULL: u8 = 8;

    /// Flowing, non-falling fluid holding `amount`, from 1 to 7.
    #[must_use]
    pub const fn flowing(amount: u8) -> Self {
        Self(Self::FULL - amount)
    }

    /// The `level` property value.
    #[must_use]
    pub const fn level(self) -> u8 {
        self.0
    }

    /// Whether the state is a source block.
    #[must_use]
    pub const fn is_source(self) -> bool {
        self.0 == 0
    }

    /// Whether the fluid falls from the cell above.
    #[must_use]
    pub const fn is_falling(self) -> bool {
        self.0 >= Self::FULL
    }

    /// Vanilla amount: 8 for sources and falling fluid, `8 - level` for flowing fluid.
    #[must_use]
    pub const fn amount(self) -> u8 {
        if self.is_source() || self.is_falling() {
            Self::FULL
        } else {
            Self::FULL - self.0
        }
    }

    /// Surface height in cell units when no fluid lies above, vanilla `amount / 9`.
    #[must_use]
    pub fn height(self) -> f32 {
        f32::from(self.amount()) / 9.0
    }
}

impl crate::BlockRegistry {
    /// Vanilla `FlowingFluid.getFlow` for the fluid in the cell `sample` reads at the origin
    /// (other cells by offset): a unit vector downhill toward lower neighbors, bent down
    /// along walls while falling. Zero for still fluid or a cell holding none.
    #[must_use]
    pub fn fluid_flow(&self, sample: impl Fn(IVec3) -> crate::BlockId) -> Vec3 {
        let state = self.state(sample(IVec3::ZERO));
        let Some(level) = state.fluid else {
            return Vec3::ZERO;
        };
        // Vanilla own height: the same fluid's level, 0 for any other cell.
        let own = |offset| {
            let other = self.state(sample(offset));
            (other.block == state.block)
                .then_some(other.fluid)
                .flatten()
                .map_or(0.0, FluidLevel::height)
        };
        let here = level.height();
        let mut flow = Vec3::ZERO;
        for side in Face::HORIZONTAL {
            let offset = side.normal();
            let height = own(offset);
            let drop = if height > 0.0 {
                here - height
            } else {
                // An open neighbor over lower fluid draws the flow toward the drop.
                let below = own(offset - IVec3::Y);
                if below > 0.0 && !self.state(sample(offset)).solid {
                    here - (below - FluidLevel::SOURCE.height())
                } else {
                    0.0
                }
            };
            flow += offset.as_vec3() * drop;
        }
        let wall = |offset: IVec3, side: Face| {
            let other = self.state(sample(offset));
            other.block != state.block
                && other
                    .occludes
                    .get(side.opposite().index())
                    .copied()
                    .unwrap_or(false)
        };
        if level.is_falling()
            && Face::HORIZONTAL.into_iter().any(|side| {
                wall(side.normal(), side)
                    || wall(side.normal() + IVec3::Y, side)
            })
        {
            flow = flow.normalize_or_zero() + Vec3::new(0.0, -6.0, 0.0);
        }
        flow.normalize_or_zero()
    }
}

impl TryFrom<u8> for FluidLevel {
    type Error = u8;

    /// Accepts the sixteen values of the vanilla `level` property.
    fn try_from(level: u8) -> Result<Self, u8> {
        (level < Self::VALUES).then_some(Self(level)).ok_or(level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Levels map to the vanilla amounts and heights, and flowing levels round-trip.
    #[test]
    fn levels_match_vanilla_amounts() {
        assert_eq!(FluidLevel::SOURCE.amount(), 8);
        assert!((FluidLevel::SOURCE.height() - 8.0 / 9.0).abs() < 1e-6);
        for amount in 1..=7 {
            let level = FluidLevel::flowing(amount);
            assert_eq!(level.amount(), amount);
            assert!(!level.is_source() && !level.is_falling());
        }
        for level in 8..16 {
            let falling = FluidLevel::try_from(level).unwrap();
            assert!(falling.is_falling());
            assert_eq!(falling.amount(), 8);
        }
        assert_eq!(FluidLevel::try_from(16), Err(16));
    }
}
