//! Grow branches in continuous tree-local space before choosing any voxel cells.
use super::{Branch, Species, species::Habit};
use crate::regional::field::{hash, unit};
use crate::regional::{TREE_HEADROOM, TREE_REACH};
use glam::{I64Vec2, Vec2, Vec3};
use std::f32::consts::TAU;
use typed_builder::TypedBuilder;

/// Base and positive spread for a growth decision. Sampling the upper
/// endpoint gives the exact factor needed by the pre-allocation bound.
#[derive(Clone, Copy)]
struct Variation(f32, f32);

impl Variation {
    /// Keep the same multiply-then-add order for samples and bounds.
    const fn at(self, fraction: f32) -> f32 {
        self.0 + self.1 * fraction
    }
}

/// A fork owns its random stream; adding a root or clipping a neighbor cannot reroll it.
#[derive(Clone, Copy, TypedBuilder)]
struct Bud {
    at: Vec3,
    heading: f32,
    reach: f32,
    radius: f32,
    level: u32,
    path: u32,
}

/// Crowded trees put more growth into height and less into large lateral branches.
#[derive(TypedBuilder)]
pub(super) struct Growth {
    species: Species,
    habit: Habit,
    seed: u64,
    size: f32,
    crowding: f32,
    branches: Vec<Branch>,
}

impl Growth {
    const SIZE: Variation = Variation(0.64, 0.58);
    const SWAY: f32 = 0.34;
    const SIDE_BEND: f32 = 0.38;
    const STILT_SPAN: Variation = Variation(5.5, 3.5);
    const STILT_RADII: Vec3 = Vec3::new(1.1, 0.89, 0.87);
    const LEAF_SCALE: Variation = Variation(0.86, 0.28);
    const LEADER_TUFT: Vec2 = Vec2::new(1.65, 3.2);
    const LEADER_MIN: Vec2 = Vec2::new(1.62, 1.56);
    const LEADER_FLARE: f32 = 1.07;
    const FROND_TAPER: Vec2 = Vec2::new(1.08, 0.92);

    /// Select a correlated maturity for trunk girth, branch length and leaf size.
    pub(super) fn new(species: Species, seed: u64, crowding: f32) -> Self {
        let age = (seed & 0xffff) as f32 / 65535.;
        Self::builder()
            .species(species)
            .habit(species.habit())
            .seed(seed)
            .size(Self::SIZE.at(age.sqrt()))
            .crowding(crowding)
            .branches(Vec::new())
            .build()
    }

    /// Use independent channels for each growth decision of a given bud.
    fn sample(&self, path: u32, channel: i64) -> f32 {
        let bits = hash(0, I64Vec2::new(i64::from(path), channel), self.seed);
        unit(bits)
    }

    /// Trunk radius, leader height and crown reach without allocating the graph.
    pub(super) fn dimensions(&self) -> Vec3 {
        let height =
            self.habit.height * self.size * (0.94 + 0.12 * self.crowding);
        let radius = (self.habit.radius * self.size).max(0.96);
        let reach = self.habit.reach * self.size * (1. - self.crowding * 0.19)
            + self.habit.leaves.x * self.size.sqrt();
        Vec3::new(radius, height, reach)
    }

    /// Crowding limits the whole stem's available lateral displacement.
    fn bend_extent(&self, height: f32) -> f32 {
        height * self.habit.lean * (1.14 - self.crowding * 0.56)
    }

    /// Derive a stem offset at a growth node. The distant leader samples the
    /// same final node without allocating the full hierarchy of lateral buds.
    fn bend(&self, node: u32, t: f32, height: f32, phase: f32) -> Vec3 {
        let direction = Vec3::new(phase.cos(), 0., phase.sin());
        let sway = Self::SWAY * (self.sample(node, 4) - 0.5);
        let bend = direction * (t * t + sway)
            + Vec3::new(-direction.z, 0., direction.x)
                * (Self::SIDE_BEND * (t * std::f32::consts::PI).sin());
        bend * self.bend_extent(height)
    }

    /// Share the exact leader offset and maturity with the horizon.
    pub(super) fn silhouette(&self) -> (Vec3, Vec3) {
        let dimensions = self.dimensions();
        let phase = self.sample(0, 1) * TAU;
        (
            dimensions,
            self.bend(Self::SEGMENTS, 1., dimensions.y, phase),
        )
    }

    const SEGMENTS: u32 = 5;
    // A mature kapok has the widest leaves. Branch bounds round inward
    // to whole voxels, so only the integer part of the pad is needed.
    const MAX_SQRT_SIZE: f32 = 1.105;
    const EDGE_PAD: i32 = (Habit::WIDEST_LEAVES
        * Self::MAX_SQRT_SIZE
        * Self::LEAF_SCALE.at(1.)
        * Branch::LEAF_PAD) as i32;

    /// A primary lateral can be anywhere along the stem. Crowding limits
    /// how much growth it can devote to horizontal extension.
    fn lateral_reach(&self, fraction: f32, random: f32) -> f32 {
        // Both tapers are widest at the lowest attachment (fraction zero).
        let taper = if self.species.has_leader() {
            (1. - fraction).powf(0.84) + 0.08
        } else {
            1.07 - 0.29 * fraction
        };
        self.habit.reach
            * self.size
            * taper
            * (1.17 - 0.26 * self.crowding)
            * (0.83 + random * 0.32)
    }

    /// Each successive fork takes a fraction of its parent's length.
    fn fork_scale(&self, random: f32) -> f32 {
        let base = if self.species.has_leader() {
            0.32
        } else {
            0.51
        };
        base + random * 0.18
    }

    /// Return the reach and endpoint radii of one flared ground root.
    fn root_shape(radius: f32, random: f32) -> (f32, Vec2) {
        let reach = (1.2 + random) * radius + 0.9;
        (reach, Vec2::new((radius * 0.76).max(0.9), 0.88))
    }

    /// Bound every axis before allocating branches. Interpolated attachment
    /// points stay inside their parent bounds, so sum one longest chain of
    /// lateral lengths. A silhouette alone misses both forks and prop roots.
    pub(super) fn horizontal_bound(&self) -> i32 {
        let dimensions = self.dimensions();
        // The two bend components are orthogonal. The centered sway can
        // add at most half its amplitude to the unit-length leader.
        let bend = self.bend_extent(dimensions.y)
            * (1. + Self::SWAY * 0.5).hypot(Self::SIDE_BEND);
        let mut reach = self.lateral_reach(0., 1.);
        let mut crown = bend + reach;
        if self.species != Species::Palm {
            let scale = self.fork_scale(1.);
            for _ in 1..self.habit.depth {
                reach *= scale;
                crown += reach;
            }
        }
        // Include the leader tuft, the widest terminal and the trunk itself.
        let leaves = self.habit.leaves.x
            * if self.species.has_leader() {
                Self::LEADER_FLARE
            } else {
                1.
            };
        let pad = (leaves.max(Self::LEADER_TUFT.x)
            * self.size.sqrt()
            * Self::LEAF_SCALE.at(1.))
        .max(Self::LEADER_MIN.x)
            * Branch::LEAF_PAD;
        let roots = if self.species == Species::Mangrove {
            bend + Self::STILT_SPAN.at(1.) * self.size
                + Self::STILT_RADII.max_element()
        } else {
            let (span, radii) = Self::root_shape(dimensions.x, 1.);
            span + radii.max_element()
        };
        (crown + pad.max(dimensions.x)).max(roots).ceil() as i32
    }

    /// A flared root fan supports a leaning, slightly curved main axis. The
    /// attachment point of each primary bough lies on a real trunk segment.
    pub(super) fn grow(mut self) -> Vec<Branch> {
        let dimensions = self.dimensions();
        let height = dimensions.y;
        let radius = dimensions.x;
        let phase = self.sample(0, 1) * TAU;
        // Stilt roots need air between them. An additional flared root fan would
        // fill these gaps around the foot of a mangrove.
        let root_count = match self.species {
            Species::Mangrove => 0,
            _ if radius > 2.4 => 6,
            _ => 4,
        };
        // Each bough forks three ways once on broad trees, then in pairs.
        // A palm emits two blades per frond, a mangrove six pairs of stilts.
        let forks = if self.species.has_leader() { 2 } else { 3 };
        let axes = if self.species == Species::Palm {
            2
        } else {
            1 + forks * ((1 << (self.habit.depth - 1)) - 1)
        };
        let roots = if self.species == Species::Mangrove {
            12
        } else {
            root_count
        };
        let count = roots + Self::SEGMENTS + axes * self.habit.laterals;
        self.branches.reserve_exact(count as usize);
        self.roots(root_count, radius, phase);
        let mut foot = Vec3::ZERO;
        let mut lower = radius;
        let mut next = 0;
        let dominant = self.species.has_leader();
        for i in 1..=Self::SEGMENTS {
            let t = i as f32 / Self::SEGMENTS as f32;
            let head = Vec3::Y * (t * height) + self.bend(i, t, height, phase);
            let upper = (radius
                * (1. - t * if dominant { 0.91 } else { 0.67 }))
            .max(0.88);
            let tip = if i == Self::SEGMENTS {
                if dominant {
                    Self::LEADER_TUFT * self.size.sqrt()
                } else {
                    self.habit.leaves * self.size.sqrt()
                }
            } else {
                Vec2::ZERO
            };
            let stem = Branch::builder()
                .start(foot)
                .end(head)
                .radii(Vec2::new(lower, upper))
                .leaf(tip)
                .build();
            self.branches.push(stem);
            if self.species == Species::Mangrove && i == 3 {
                self.prop_roots(stem, phase);
            }
            next = self.laterals(stem, i, next, phase);
            foot = head;
            lower = upper;
        }
        debug_assert_eq!(self.branches.len(), count as usize);
        self.branches
    }

    /// Spread the flared root fan around the trunk at ground level.
    fn roots(&mut self, root_count: u32, radius: f32, phase: f32) {
        for n in 0..root_count {
            let angle = phase
                + (n as f32 + 0.4 * self.sample(n, 2))
                    * (TAU / root_count as f32);
            let (reach, radii) = Self::root_shape(radius, self.sample(n, 3));
            let end = Vec3::new(angle.cos() * reach, -2.5, angle.sin() * reach);
            self.branches.push(
                Branch::builder()
                    .start(Vec3::Y * (1.4 + radius * 0.77))
                    .end(end)
                    .radii(radii)
                    .build(),
            );
        }
    }

    /// A mangrove supports its stem on a ring of arched stilts.
    fn prop_roots(&mut self, stem: Branch, phase: f32) {
        // Prop roots arch out from a live stem node before diving
        // into the mud. Rasterization clips them at the actual shore.
        let [base, joint, tip] = Self::STILT_RADII.to_array();
        for n in 0..6 {
            let heading =
                phase + (n as f32 + self.sample(n, 25) * 0.38) * TAU / 6.;
            let outward = Vec3::new(heading.cos(), 0., heading.sin());
            let start =
                stem.start.lerp(stem.end, 0.36 + 0.63 * self.sample(n, 26));
            let reach = Self::STILT_SPAN.at(self.sample(n, 27)) * self.size;
            let knee = start + outward * (0.57 * reach) - Vec3::Y * 0.65;
            let toe = (start + outward * reach).with_y(-3.);
            self.branches.push(
                Branch::builder()
                    .start(start)
                    .end(knee)
                    .radii(Vec2::new(base, joint))
                    .build(),
            );
            self.branches.push(
                Branch::builder()
                    .start(knee)
                    .end(toe)
                    .radii(Vec2::new(joint, tip))
                    .build(),
            );
        }
    }

    /// Attach all primary boughs up to the end of the current stem segment.
    fn laterals(
        &mut self,
        stem: Branch,
        i: u32,
        mut next: u32,
        phase: f32,
    ) -> u32 {
        let dominant = self.species.has_leader();
        let t = i as f32 / Self::SEGMENTS as f32;
        while next < self.habit.laterals {
            // Azimuth advances by a golden angle; jitter along the parent
            // prevents a repetitive spiral on the large conifers.
            let path = next + 1;
            let fraction = (next as f32 + self.sample(path, 5) * 0.88)
                / self.habit.laterals as f32;
            let slot = self.habit.first + fraction * (1. - self.habit.first);
            if slot > t {
                break;
            }
            let local =
                (slot * Self::SEGMENTS as f32 - (i - 1) as f32).clamp(0., 1.);
            let reach = self.lateral_reach(fraction, self.sample(path, 6));
            let girth = stem.radii.x + (stem.radii.y - stem.radii.x) * local;
            self.sprout(
                Bud::builder()
                    .at(stem.start.lerp(stem.end, local))
                    .heading(
                        phase
                            + next as f32 * 2.399_963
                            + self.sample(path, 7) * 0.63,
                    )
                    .reach(reach)
                    .radius(
                        (girth * if dominant { 0.41 } else { 0.79 }).max(0.88),
                    )
                    .level(1)
                    .path(path)
                    .build(),
            );
            next += 1;
        }
        next
    }

    /// Recursively fork each limb on its own axis. Weeping shoots turn down,
    /// savanna crowns flatten, and spires develop dense sweeping skirts.
    fn sprout(&mut self, bud: Bud) {
        let terminal = bud.level == self.habit.depth;
        let dominant = self.species.has_leader();
        let random = self.sample(bud.path, 11);
        if self.species == Species::Palm {
            self.frond(bud, random);
            return;
        }
        let rise = self.species.rise(bud.level, terminal, random);
        let drooping = self.species == Species::Willow && terminal;
        let (sine, cosine) = bud.heading.sin_cos();
        let horizontal = if drooping { 0.32 } else { 1. };
        let displacement =
            Vec3::new(horizontal * cosine, rise, horizontal * sine) * bud.reach;
        // A hard, tree-relative growth budget bounds the horizontal dependency
        // even for a mature kapok growing away from a steep bank.
        let limit = (TREE_REACH - Self::EDGE_PAD) as f32;
        let end = (bud.at + displacement).clamp(
            Vec3::new(-limit, 2.2, -limit),
            Vec3::new(limit, (TREE_HEADROOM - Self::EDGE_PAD) as f32, limit),
        );
        let upper = (bud.radius * 0.56).max(0.88);
        let mut leaf = Vec2::ZERO;
        if terminal {
            let scale = self.size.sqrt()
                * Self::LEAF_SCALE.at(self.sample(bud.path, 12));
            leaf = self.habit.leaves * scale;
            if dominant {
                leaf *= (0.62 + bud.reach * 0.18).min(Self::LEADER_FLARE);
                leaf = leaf.max(Self::LEADER_MIN);
            }
            if drooping {
                leaf.x *= 0.63;
            }
        }
        self.branches.push(
            Branch::builder()
                .start(bud.at)
                .end(end)
                .radii(Vec2::new(bud.radius, upper))
                .leaf(leaf)
                .woody(if terminal { 0.38 } else { 1. })
                .build(),
        );
        if terminal {
            return;
        }
        let count = if dominant || bud.level > 1 { 2 } else { 3 };
        for n in 0..count {
            let path = bud.path * 5 + n + 64;
            let slot =
                (n as f32 + 0.65 + self.sample(path, 13) * 0.33) / count as f32;
            let turn = if n % 2 == 0 { 1. } else { -1. };
            let angle = turn * (0.29 + self.sample(path, 14) * 0.89);
            let reach = bud.reach * self.fork_scale(self.sample(path, 15));
            self.sprout(
                Bud::builder()
                    .at(bud.at.lerp(end, slot))
                    .heading(bud.heading + angle)
                    .reach(reach)
                    .radius(upper)
                    .level(bud.level + 1)
                    .path(path)
                    .build(),
            );
        }
    }

    /// Arch a leaf blade outward and then down without a woody lateral.
    fn frond(&mut self, bud: Bud, random: f32) {
        // A palm has no woody lateral forks. Each frond arches from the
        // crown in two continuous leaf blades with a narrowing outer tip.
        let direction = Vec3::new(bud.heading.cos(), 0., bud.heading.sin());
        let size = self.size.sqrt();
        let joint = bud.at
            + direction * (0.48 * bud.reach)
            + Vec3::Y * ((0.78 + 1.9 * random) * size);
        let tip = joint + direction * (0.52 * bud.reach)
            - Vec3::Y * ((4.6 - 3.2 * random) * size);
        for (start, end, taper) in [
            (bud.at, joint, Self::FROND_TAPER.x),
            (joint, tip, Self::FROND_TAPER.y),
        ] {
            self.branches.push(
                Branch::builder()
                    .start(start)
                    .end(end)
                    .radii(Vec2::ZERO)
                    .leaf(self.habit.leaves * size * taper)
                    .build(),
            );
        }
    }
}

const _: () = assert!(
    Growth::MAX_SQRT_SIZE * Growth::MAX_SQRT_SIZE >= Growth::SIZE.at(1.)
        && Growth::FROND_TAPER.x <= Growth::LEAF_SCALE.at(1.)
        && Growth::FROND_TAPER.y <= Growth::LEAF_SCALE.at(1.)
        && Growth::EDGE_PAD < TREE_REACH
        && Growth::EDGE_PAD < TREE_HEADROOM
);

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared crown padding must cover every growth habit, including
    /// terminal conifer flares and the minimum size of a leader tuft.
    #[test]
    fn every_species_fits_the_shared_leaf_budget() {
        for &species in Species::ALL {
            let mut extent = species.habit().leaves.max_element();
            if species.has_leader() {
                extent = (extent * Growth::LEADER_FLARE)
                    .max(Growth::LEADER_TUFT.max_element())
                    .max(Growth::LEADER_MIN.max_element());
            }
            assert!(extent <= Habit::WIDEST_LEAVES, "{species:?} {extent}");
        }
    }
}
