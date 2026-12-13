//! Region-independent tree roots, silhouettes and crown clipping.
use super::{
    erosion::Region,
    field::hash,
    palette::Palette,
    profile::{Cover, Crown},
};
use crate::WorldgenConfig;
use glam::{I64Vec2, IVec2};
use typed_builder::TypedBuilder;
use voxel_block::BlockId;
use voxel_chunk::{CellVisual, Chunk};

/// A jittered world-space root owns its whole crown, even across a region boundary.
#[derive(TypedBuilder)]
pub(super) struct Tree {
    root: IVec2,
    ground: i32,
    height: i32,
    radius: i32,
    crown: Crown,
    color: [u8; 3],
    seed: u64,
}

impl Tree {
    const REACH: i32 = 5;
    const LAST: i32 = Chunk::SIZE - 1;
    const STRIDE: i64 = 6;

    /// Enumerate candidates in a fixed global order and clip only after evaluating their roots.
    pub(super) fn grove(
        config: &WorldgenConfig,
        region: &Region,
        origin: I64Vec2,
    ) -> Vec<Self> {
        let mut trees = Vec::new();
        let edge = I64Vec2::splat(i64::from(Self::REACH));
        let stride = I64Vec2::splat(Self::STRIDE);
        let lo = (origin - edge).div_euclid(stride);
        let hi = (origin + edge + I64Vec2::splat(i64::from(Self::LAST)))
            .div_euclid(stride);
        for z in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let cell = I64Vec2::new(x, z);
                let bits = hash(config.seed, cell, 80);
                let root = cell * stride
                    + I64Vec2::new((bits % 5) as i64, ((bits >> 8) % 5) as i64);
                let delta = root - origin;
                if delta.min_element() < -i64::from(Self::REACH)
                    || delta.max_element() > i64::from(Self::LAST + Self::REACH)
                {
                    continue;
                }
                let s = region.surface(config, root);
                if s.terrain.water.is_some()
                    || !matches!(
                        s.cover,
                        Cover::Snow | Cover::Meadow | Cover::Mud
                    )
                {
                    continue;
                }
                let density = s.profile.trees
                    * (0.74 + 0.36 * s.moisture)
                    * (config.tree_chance * 50.);
                if ((bits >> 40) as f32 / 16_777_216.) >= density {
                    continue;
                }
                // Species selection uses the root's climate, also when a neighboring tile draws it.
                let crown = match s.profile.crown {
                    Crown::Mixed if bits & 1 == 0 => Crown::Conifer,
                    Crown::Mixed => Crown::Round,
                    other => other,
                };
                let height = match crown {
                    Crown::Jungle => 14 + ((bits >> 20) % 10) as i32,
                    Crown::Flat | Crown::Willow => {
                        5 + ((bits >> 20) % 4) as i32
                    },
                    _ => 7 + ((bits >> 20) % 10) as i32,
                };
                let mut color = s.colors.map_or([67, 132, 65], |c| c.foliage);
                if crown == Crown::Conifer {
                    color = color.map(|c| c.saturating_sub(16));
                }
                trees.push(
                    Self::builder()
                        .root(delta.as_ivec2())
                        .ground(s.terrain.ground)
                        .height(height)
                        .radius(3 + ((bits >> 27) % 3) as i32)
                        .crown(crown)
                        .color(color)
                        .seed(bits)
                        .build(),
                );
            }
        }
        trees
    }

    /// Highest potentially occupied cell, used to skip all other vertical slices.
    pub(super) fn top(&self) -> i32 {
        self.ground + self.height + 2
    }

    /// Clip the crown in tile-local coordinates to avoid overflow at the edge of i32 space.
    #[expect(
        clippy::indexing_slicing,
        reason = "Clipped x, y and z are each in 0..32."
    )]
    pub(super) fn draw(
        &self,
        bottom: i32,
        ids: &Palette,
        cells: &mut [BlockId],
        colors: &mut [CellVisual],
    ) {
        let top = self.top();
        let first = (self.ground + 1).max(bottom);
        let last = top.min(bottom + Self::LAST);
        for y in first..=last {
            let below = top - y;
            let r = match self.crown {
                Crown::Conifer if below > self.height * 2 / 3 => 0,
                Crown::Conifer => {
                    (1 + below / 3 + below % 3 / 2).min(self.radius)
                },
                Crown::Flat => match below {
                    0 => self.radius - 2,
                    1 | 2 => self.radius,
                    3 => 2,
                    _ => 0,
                },
                Crown::Willow if below > self.radius && below < self.height => {
                    self.radius
                },
                Crown::Jungle if below <= 4 => {
                    (self.radius - 1 + below / 2).min(Self::REACH)
                },
                _ => {
                    let dy = below - self.radius + 1;
                    ((self.radius * self.radius - dy * dy).max(0) as f32)
                        .sqrt()
                        .round() as i32
                },
            };
            for z in
                (self.root.y - r).max(0)..=(self.root.y + r).min(Self::LAST)
            {
                for x in
                    (self.root.x - r).max(0)..=(self.root.x + r).min(Self::LAST)
                {
                    let delta = IVec2::new(x, z) - self.root;
                    let index =
                        (x + Chunk::SIZE * (z + Chunk::SIZE * (y - bottom)))
                            .cast_unsigned() as usize;
                    let trunk = delta == IVec2::ZERO
                        && below
                            >= if matches!(
                                self.crown,
                                Crown::Conifer | Crown::Flat
                            ) {
                                2
                            } else {
                                self.radius
                            };
                    // Roots are admitted only above dry ground, so a trunk can
                    // displace a scatter sprite or a leaf from an earlier crown.
                    if trunk {
                        cells[index] = ids.wood;
                        colors[index] = CellVisual::Pigment([83, 59, 41]);
                    } else if cells[index] == BlockId::AIR
                        && (r > 0 || self.crown == Crown::Conifer && below == 0)
                    {
                        let bits = hash(y, delta.as_i64vec2(), self.seed);
                        // Broken strands at the rim give willows a hanging skirt.
                        if self.crown == Crown::Willow
                            && below > self.radius
                            && (delta.length_squared() < (r - 1).pow(2)
                                || !hash(0, delta.as_i64vec2(), self.seed)
                                    .is_multiple_of(3))
                        {
                            continue;
                        }
                        if delta.length_squared() > r * r + (bits % 3) as i32 {
                            continue;
                        }
                        cells[index] = ids.leaves;
                        let shade = ((bits >> 13) % 17) as u8;
                        colors[index] = CellVisual::Pigment(
                            self.color.map(|v| v.saturating_add(shade)),
                        );
                    }
                }
            }
        }
    }
}
