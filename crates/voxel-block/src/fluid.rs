//! Vanilla fluid levels: how much water a state holds and how high it stands.

use glam::{IVec3, Vec3};

use crate::{BlockId, BlockRegistry, BlockState, Face, SupportType};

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

impl BlockState {
    /// Test the neighbor's boundary against the actual clipped fluid quad. An Up face
    /// touches the whole bottom. A Down face touches a top only if every corner reaches
    /// the ceiling. Vertical sides must cover the higher endpoint of the fluid edge.
    #[must_use]
    #[inline]
    pub fn occludes_fluid(&self, side: Face, corners: &[Vec3; 4]) -> bool {
        let full = self.occludes.get(side.index()).copied().unwrap_or(false);
        match side {
            Face::Up => full,
            Face::Down => full && corners.iter().all(|p| p.y >= 1.0),
            _ => {
                full || self.partial_sides.as_ref().is_some_and(|partial| {
                    let reach = corners.iter().map(|p| p.y).fold(0., f32::max);
                    partial.covers_strip(side, reach)
                })
            },
        }
    }
}

impl BlockRegistry {
    /// Recognize a source state consistently in both palette probes and individual cells.
    #[must_use]
    #[inline]
    pub fn is_fluid_source(&self, id: BlockId) -> bool {
        self.state(id).fluid == Some(FluidLevel::SOURCE)
    }

    /// Vanilla `FlowingFluid.getFlow` for the fluid in the cell `sample` reads at the origin
    /// (other cells by offset): a unit vector downhill toward lower neighbors, bent down
    /// along walls while falling. Zero for still fluid or a cell holding none.
    #[must_use]
    pub fn fluid_flow(&self, sample: impl Fn(IVec3) -> BlockId) -> Vec3 {
        // Physics samples the world directly, while the mesher already knows each face.
        self.fluid_flow_from(
            self.state(sample(IVec3::ZERO)),
            |side| sample(side.normal()),
            &sample,
        )
    }

    /// Compute the current from the center and its face neighbors. Only an open lip or
    /// a falling column needs extra samples one level below or above the neighbor.
    #[must_use]
    pub fn fluid_flow_from(
        &self,
        state: &BlockState,
        neighbor: impl Fn(Face) -> BlockId,
        sample: impl Fn(IVec3) -> BlockId,
    ) -> Vec3 {
        let Some(level) = state.fluid else {
            return Vec3::ZERO;
        };
        // All own heights have the same denominator. Use integer-valued amounts until
        // normalization so equal currents cancel exactly, including at an open ledge.
        let here = f32::from(level.amount());
        let mut flow = Vec3::ZERO;
        let mut against_wall = false;
        for side in Face::HORIZONTAL {
            let offset = side.normal();
            let id = neighbor(side);
            let adjacent = self.state(id);
            if level.is_falling() && !against_wall {
                // Glass is sturdy even when it transmits light. Ice is explicitly exempt.
                let wall = |id, other: &BlockState| {
                    other.solid
                        && other
                            .is_face_sturdy(side.opposite(), SupportType::Full)
                        && !self.ice.is_some_and(|tag| self.has_tag(id, tag))
                };
                against_wall = wall(id, adjacent) || {
                    let above = sample(offset + IVec3::Y);
                    wall(above, self.state(above))
                };
            }
            let drop = match adjacent.fluid {
                Some(other) if adjacent.block == state.block => {
                    here - f32::from(other.amount())
                },
                None if !adjacent.solid => {
                    // Only an open neighbor above this fluid can draw a current over a lip.
                    let below = self.state(sample(offset - IVec3::Y));
                    let Some(other) =
                        below.fluid.filter(|_| below.block == state.block)
                    else {
                        continue;
                    };
                    here + f32::from(FluidLevel::FULL - other.amount())
                },
                _ => continue,
            };
            flow += offset.as_vec3() * drop;
        }
        if against_wall {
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
