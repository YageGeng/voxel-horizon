//! Fixed-step motion always rechecks the next sweep against installed terrain.

use super::*;
use crate::ReadVoxels;
use navigation::{Travel, Water};
use voxel_physics::{PLAYER_FIXED_DT, PlayerMotion, VoxelCollider};

impl Travel<'_, '_> {
    /// Approach the surface or a validated dry bank while clipping the whole moving body.
    fn swim(
        &self,
        feet: Vec3,
        target: Option<Vec3>,
        horizontal: Vec3,
    ) -> voxel_physics::Sweep {
        // Rise in bounded steps even if the bank search failed or is waiting for a slice.
        let surface = self
            .view
            .fluid_surface(feet)
            .or_else(|| self.view.fluid_surface(feet + Vec3::Y * 0.35))
            .unwrap_or(feet.y + 0.25);
        let height = target.map_or(surface - 0.25, |p| p.y.max(surface - 0.25));
        let motion = horizontal
            .clamp_length_max(self.speed * PLAYER_FIXED_DT)
            .with_y((height - feet.y).clamp(-0.12, 0.12));
        VoxelCollider::new(&self.view)
            .sweep(Animal::bounds_at(self.kind, feet), motion)
    }
}

impl Animal {
    /// Bedrock models look down negative Z at zero yaw.
    pub(super) fn face(&mut self, target: Vec3) {
        let delta = self.position() - target;
        if delta.xz().length_squared() > 1e-6 {
            self.record.yaw = delta.x.atan2(delta.z);
        }
    }

    /// Deflect only a little and only when advancing, so narrow gates stay passable.
    fn avoid(&self, desired: Vec3, neighbors: &[Vec3]) -> Vec3 {
        let distance = desired.length();
        if distance < 0.3 {
            return desired;
        }
        let forward = desired / distance;
        let sideways = forward.cross(Vec3::Y);
        let mut nudge = 0.;
        for &other in neighbors {
            let delta = other - self.position();
            if delta.length_squared() >= 1.2 || delta.dot(forward) <= 0. {
                continue;
            }
            let across = delta.dot(sideways);
            nudge -= across.signum() * (1. - delta.length()).max(0.);
        }
        desired + sideways * (nudge * 0.18 * distance)
    }

    /// Recover an externally displaced body without pushing through a second wall.
    fn separate(
        &mut self,
        travel: &Travel<'_, '_>,
        census: &mut Census,
    ) -> bool {
        let collider = VoxelCollider::new(&travel.view);
        let body = self.bounds();
        let Some(offset) = collider.separation(body) else {
            return false;
        };
        if offset == Vec3::ZERO {
            return true;
        }
        let next = self.position() + offset;
        if offset.length_squared() > 4.
            || (collider.sweep(body, offset).delta - offset).length_squared()
                > 1e-6
            || collider.separation(body.translated(offset)) != Some(Vec3::ZERO)
            || !self.relocate(census, next)
        {
            return false;
        }
        self.nav.stop();
        self.velocity = Vec3::ZERO;
        true
    }

    /// A single grounded, airborne or buoyant tick. Returning false parks this same identity.
    fn move_body(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        census: &mut Census,
        neighbors: &[Vec3],
        tick: u64,
    ) -> bool {
        let travel = Travel {
            view: terrain.reader.view(),
            kind: self.kind(),
            speed: self.speed(),
        };
        if !self.separate(&travel, census) {
            return false;
        }
        let collider = VoxelCollider::new(&travel.view);
        let feet = self.position();
        let body = self.bounds();
        // The contact sweep already gives the full allowed drop for a resting body.
        let support = collider.sweep(body, Vec3::NEG_Y * 0.01);
        let grounded = support.blocked.y && self.velocity.y <= 0.;
        // Separation invalidates the previous sample through relocate; otherwise consume
        // the fixed step's decision sample exactly once, even on stationary ticks.
        let water = self.water.take().unwrap_or_else(|| travel.water(feet));
        // A voxel above the world is reported as air, never certify it as a refuge.
        if grounded
            && water != Water::Swim
            && Self::fits_world(self.kind(), feet)
        {
            self.record.last_safe = feet;
        }
        let waypoint = self.nav.waypoint(terrain, feet, tick);
        let target = waypoint.map(|(p, _)| p);
        let delta = target.map_or(Vec3::ZERO, |p| p - feet);
        let ledge = grounded
            && delta.y > PlayerMotion::STEP_HEIGHT + 0.001
            && delta.y <= 1.01;
        let approach = if ledge {
            travel.takeoff(feet, feet + delta) - feet
        } else {
            Vec3::ZERO
        };
        // Follow the exact preview at a ledge or on a verified shortcut. A soft nudge
        // could otherwise take the footprint off its supported line at a cliff.
        let horizontal = if approach.length_squared() > 1e-7 {
            approach
        } else if ledge
            || !grounded
            || waypoint.is_some_and(|(_, direct)| direct)
        {
            delta.with_y(0.)
        } else {
            self.avoid(delta.with_y(0.), neighbors)
        };
        let (sweep, vertical) = if water == Water::Swim {
            (travel.swim(feet, target, horizontal), 0.)
        } else if grounded && target.is_none() {
            // Still check support and fluid every tick, but avoid sweeping the same
            // stationary footprint again under the longer gravity displacement.
            (support, 0.)
        } else {
            let jump = ledge
                && approach.length_squared() <= 1e-7
                && water == Water::Dry;
            let initial = if jump {
                PlayerMotion::JUMP_SPEED
            } else {
                self.velocity.y
            };
            travel.stride(feet, horizontal, initial, grounded && !jump)
        };
        let next = feet + sweep.delta;
        if !Self::fits_world(self.kind(), next) {
            // Revalidate the old refuge after terrain edits instead of falling out of the world.
            let next = self.record.last_safe;
            self.nav.stop();
            self.velocity = Vec3::ZERO;
            if !Self::fits_world(self.kind(), next)
                || !terrain.ready(next)
                || collider.separation(Animal::bounds_at(self.kind(), next))
                    != Some(Vec3::ZERO)
                || !collider
                    .sweep(
                        Animal::bounds_at(self.kind(), next),
                        Vec3::NEG_Y * 0.02,
                    )
                    .blocked
                    .y
                || travel.water(next) == Water::Swim
            {
                return false;
            }
            // The rejected displacement must never overwrite the stationary refuge velocity.
            return self.relocate(census, next);
        }
        // Preserve heading on a refused boundary transfer, just as we preserve position.
        if next != feet
            && (!terrain.ready(next) || !self.relocate(census, next))
        {
            self.nav.fail(tick, 15);
            self.velocity = Vec3::ZERO;
            return true;
        }
        // A successful search is only a proposal. A refused census transfer or a
        // blocked sweep must keep the original failure deadline until actual travel.
        if target.is_some() && (next - feet).xz().dot(horizontal.xz()) > 1e-7 {
            self.nav.failed_since = None;
        }
        // Motion into a solid door or changed ledge never consumes a waypoint.
        if target.is_some()
            && horizontal.length_squared() > 0.001
            && sweep.delta.xz().length_squared() < 1e-7
            && grounded
            && vertical <= 0.
        {
            self.brain.stalled = self.brain.stalled.saturating_add(1);
            if self.brain.stalled >= 6 {
                self.nav.fail(tick, 15);
                self.brain.stalled = 0;
            }
        } else {
            self.brain.stalled = 0;
        }
        self.velocity = (sweep.delta / PLAYER_FIXED_DT).with_y(vertical);
        // The actual water level drives the heron's gait even during a food-led crossing.
        if matches!(
            self.action,
            AnimalAction::Walk | AnimalAction::Wade | AnimalAction::Follow
        ) {
            let action = if water == Water::Wade {
                AnimalAction::Wade
            } else if self.following().is_some() {
                AnimalAction::Follow
            } else {
                AnimalAction::Walk
            };
            self.transition(action, tick);
        }
        true
    }
}

impl Animals {
    /// Snapshot neighbor feet once to avoid dependence on which animal moved first.
    pub(super) fn advance(
        &mut self,
        terrain: &AnimalTerrain<'_, '_>,
        visitors: &[AnimalVisitor],
        tick: u64,
    ) {
        let neighbors: Vec<_> = self
            .active
            .values()
            .map(Animal::position)
            .chain(visitors.iter().map(|v| v.position))
            .collect();
        let mut blocked = Vec::new();
        for (&key, animal) in &mut self.active {
            if !animal.move_body(terrain, &mut self.census, &neighbors, tick) {
                blocked.push(key);
            }
        }
        for key in blocked {
            self.park(key);
        }
    }
}
