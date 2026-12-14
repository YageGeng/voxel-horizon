//! Voxel collision: AABB sweeps and DDA ray casts against block boxes.

mod clearance;
mod player;
pub use player::*;
mod raycast;
mod sweep;

pub use raycast::Ray;

use glam::{BVec3, IVec3, Vec3};
use voxel_block::{Aabb, Face};

/// Block boxes of the world, in cell units relative to each cell.
pub trait SolidQuery {
    /// Boxes that stop movement in `cell`.
    fn collision_boxes(&self, cell: IVec3) -> &[Aabb];
    /// Boxes that stop rays in `cell`.
    fn selection_boxes(&self, cell: IVec3) -> &[Aabb];
}

/// Motion and contacts returned by the collider's sweeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sweep {
    /// Movement actually allowed.
    pub delta: Vec3,
    /// Axes on which the requested movement was cut short.
    pub blocked: BVec3,
}

impl Sweep {
    /// Gap kept between a moving body and the surface it stops at, so the
    /// next sweep does not start inside it.
    pub const SKIN: f32 = 1e-4;
}

/// A ray hit on a block's selection box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    /// Cell of the block that was hit.
    pub cell: IVec3,
    /// Face of the box the ray entered through.
    pub face: Face,
    /// World position of the hit.
    pub point: Vec3,
}

/// Collision and ray queries against a [`SolidQuery`].
pub struct VoxelCollider<'a, Q: SolidQuery> {
    query: &'a Q,
}

impl<'a, Q: SolidQuery> VoxelCollider<'a, Q> {
    /// Wraps a world query.
    pub fn new(query: &'a Q) -> Self {
        Self { query }
    }
}

#[cfg(test)]
mod tests {
    use glam::{IVec3, Vec3};
    use voxel_block::{Aabb, Face};

    use super::*;

    const FULL: &[Aabb] = &[Aabb::FULL];
    const SLAB: &[Aabb] = &[Aabb {
        min: Vec3::ZERO,
        max: Vec3::new(1.0, 0.5, 1.0),
    }];
    const OVERHANG: &[Aabb] = &[Aabb {
        min: Vec3::new(0.0, 0.35, 0.0),
        max: Vec3::ONE,
    }];

    const TALL_GATE: &[Aabb] = &[Aabb {
        min: Vec3::new(0.375, 0.0, 0.0),
        max: Vec3::new(0.625, 1.5, 1.0),
    }];

    /// Ground below y=0, a wall, bottom slabs under two ceiling heights and a tall gate.
    struct FlatWorld;

    impl SolidQuery for FlatWorld {
        fn collision_boxes(&self, cell: IVec3) -> &[Aabb] {
            match cell {
                c if c.y < 0 => FULL,
                IVec3 { x: 3, y: 0, z: 0 } => FULL,
                IVec3 {
                    x: 5,
                    y: 0,
                    z: 0..=1,
                } => SLAB,
                IVec3 { x: 5, y: 2, z: 0 } => OVERHANG,
                IVec3 { x: 5, y: 2, z: 1 } => FULL,
                IVec3 { x: 1, y: 31, z: 0 } => TALL_GATE,
                _ => &[],
            }
        }
        fn selection_boxes(&self, cell: IVec3) -> &[Aabb] {
            self.collision_boxes(cell)
        }
    }

    /// A floor up to the solid (unloaded) region beginning at x=2.
    struct UnloadedBeyond;

    impl SolidQuery for UnloadedBeyond {
        fn collision_boxes(&self, cell: IVec3) -> &[Aabb] {
            if cell.x >= 2 || cell.y < 0 { FULL } else { &[] }
        }
        fn selection_boxes(&self, cell: IVec3) -> &[Aabb] {
            self.collision_boxes(cell)
        }
    }

    /// Only the block at (-33, -1, -2).
    struct Lonely;

    impl SolidQuery for Lonely {
        fn collision_boxes(&self, cell: IVec3) -> &[Aabb] {
            // Either side of the chunk border at x = -32.
            if cell == IVec3::new(-33, -1, -2) || cell == IVec3::new(-32, 5, 0)
            {
                FULL
            } else {
                &[]
            }
        }
        fn selection_boxes(&self, cell: IVec3) -> &[Aabb] {
            self.collision_boxes(cell)
        }
    }

    fn player_at(x: f32, feet: f32, z: f32) -> Aabb {
        Aabb {
            min: Vec3::new(x - 0.3, feet, z - 0.3),
            max: Vec3::new(x + 0.3, feet + 1.8, z + 0.3),
        }
    }

    /// Elevated feet still collide with the fence in the chunk below them.
    #[test]
    fn tall_barrier_blocks_both_sides_and_supports_a_landing() {
        let collider = VoxelCollider::new(&FlatWorld);
        for (x, dx) in [(0.5, 2.0), (2.5, -2.0)] {
            let hit = collider.sweep(player_at(x, 32.27, 0.5), Vec3::X * dx);
            assert!(hit.blocked.x);
        }
        let fall = collider.sweep(player_at(1.5, 33.1, 0.5), Vec3::NEG_Y);
        assert!(fall.blocked.y);
        assert!((33.1 + fall.delta.y - 32.5).abs() < 0.001);
    }

    #[test]
    fn falls_and_lands_on_ground() {
        let c = VoxelCollider::new(&FlatWorld);
        let s = c.sweep(player_at(0.5, 2.0, 0.5), Vec3::new(0.0, -5.0, 0.0));
        assert!(s.blocked.y);
        assert!((s.delta.y + 2.0).abs() < 1e-3);
    }

    #[test]
    fn resting_on_ground_stays_put() {
        let c = VoxelCollider::new(&FlatWorld);
        let s = c
            .sweep(player_at(0.5, Sweep::SKIN, 0.5), Vec3::new(0.0, -0.1, 0.0));
        assert!(s.blocked.y);
        assert!(s.delta.y.abs() < 1e-6);
    }

    #[test]
    fn wall_stops_horizontal_motion() {
        let c = VoxelCollider::new(&FlatWorld);
        let body = player_at(1.5, 0.0, 0.5);
        let s = c.sweep(body, Vec3::new(5.0, 0.0, 0.0));
        assert!(s.blocked.x);
        assert!((body.max.x + s.delta.x - (3.0 - Sweep::SKIN)).abs() < 1e-4);
    }

    #[test]
    fn stands_on_bottom_slab() {
        let c = VoxelCollider::new(&FlatWorld);
        let s = c.sweep(player_at(5.5, 2.0, 0.5), Vec3::new(0.0, -5.0, 0.0));
        assert!((2.0 + s.delta.y - 0.5).abs() < 1e-3);
    }

    /// A slab needs only its own rise in headroom, while a lower ceiling preserves wall sliding.
    #[test]
    fn stepping_under_a_ceiling_uses_the_ledge_height() {
        let c = VoxelCollider::new(&FlatWorld);
        let walking = Vec3::new(0.08, -0.01, 0.03);
        for (z, expected_rise, blocked_x) in
            [(0.5, 0.5, false), (1.5, 0.0, true)]
        {
            let step = c.sweep_with_step(
                player_at(4.69, Sweep::SKIN, z),
                walking,
                0.6,
            );
            assert!((step.delta.y - expected_rise).abs() < 0.001, "{step:?}");
            assert_eq!(step.blocked.x, blocked_x);
            assert!((step.delta.z - 0.03).abs() < 0.001);
            assert!(step.blocked.y);
        }
    }

    /// Airborne motion beside the slab and grounded motion into a full wall keep the ordinary slide.
    #[test]
    fn airborne_movement_and_high_walls_keep_the_ordinary_sweep() {
        let c = VoxelCollider::new(&FlatWorld);
        let falling = Vec3::new(0.08, -0.01, 0.03);
        for (feet, delta) in [
            (player_at(4.69, 0.2, 0.5), falling),
            (player_at(4.69, 0.0, 0.5), falling.with_y(0.1)),
            (player_at(2.69, Sweep::SKIN, 0.5), falling),
        ] {
            let ordinary = c.sweep(feet, delta);
            assert!(ordinary.blocked.x && !ordinary.blocked.z);
            assert_eq!(c.sweep_with_step(feet, delta, 0.6), ordinary);
        }
    }

    /// The chunk boundary must remain solid while both sweeping and attempting a step.
    #[test]
    fn moving_into_unloaded_cells_is_blocked() {
        let c = VoxelCollider::new(&UnloadedBeyond);
        let body = player_at(0.5, 0.0, 0.5);
        let s = c.sweep(body, Vec3::new(3.0, 0.0, 0.0));
        assert!(s.blocked.x);
        assert!((body.max.x + s.delta.x - (2.0 - Sweep::SKIN)).abs() < 1e-4);
        let walking = Vec3::new(3.0, -0.01, 0.1);
        let step = c.sweep_with_step(body, walking, 0.6);
        assert_eq!(step, c.sweep(body, walking));
        assert!(step.blocked.x && step.blocked.y && !step.blocked.z);
    }

    #[test]
    fn ray_hits_wall_face_west() {
        let c = VoxelCollider::new(&FlatWorld);
        let hit = c
            .raycast(
                Ray {
                    origin: Vec3::new(1.5, 0.5, 0.5),
                    dir: Vec3::X,
                },
                5.0,
            )
            .unwrap();
        assert_eq!(hit.cell, IVec3::new(3, 0, 0));
        assert_eq!(hit.face, Face::West);
        assert!((hit.point.x - 3.0).abs() < 1e-5);
    }

    #[test]
    fn ray_with_negative_coords_hits_correct_cell() {
        let c = VoxelCollider::new(&Lonely);
        let hit = c
            .raycast(
                Ray {
                    origin: Vec3::new(-30.5, -0.5, -1.5),
                    dir: Vec3::NEG_X,
                },
                5.0,
            )
            .unwrap();
        assert_eq!(hit.cell, IVec3::new(-33, -1, -2));
        assert_eq!(hit.face, Face::East);
    }

    #[test]
    fn ray_hits_first_cell_of_negative_chunk() {
        let c = VoxelCollider::new(&Lonely);
        // From the -X side, the ray enters cell -32 through its West face.
        let hit = c
            .raycast(
                Ray {
                    origin: Vec3::new(-34.5, 5.5, 0.5),
                    dir: Vec3::X,
                },
                5.0,
            )
            .unwrap();
        assert_eq!(hit.cell, IVec3::new(-32, 5, 0));
        assert_eq!(hit.face, Face::West);
        assert!((hit.point.x + 32.0).abs() < 1e-5);
    }

    #[test]
    fn ray_down_hits_ground_top() {
        let c = VoxelCollider::new(&FlatWorld);
        let hit = c
            .raycast(
                Ray {
                    origin: Vec3::new(7.5, 1.6, 7.5),
                    dir: Vec3::NEG_Y,
                },
                5.0,
            )
            .unwrap();
        assert_eq!(hit.cell, IVec3::new(7, -1, 7));
        assert_eq!(hit.face, Face::Up);
    }

    #[test]
    fn ray_ignores_space_above_slab() {
        let c = VoxelCollider::new(&FlatWorld);
        assert!(
            c.raycast(
                Ray {
                    origin: Vec3::new(5.5, 0.9, -1.0),
                    dir: Vec3::Z
                },
                3.0
            )
            .is_none()
        );
        let hit = c
            .raycast(
                Ray {
                    origin: Vec3::new(5.5, 0.3, -1.0),
                    dir: Vec3::Z,
                },
                3.0,
            )
            .unwrap();
        assert_eq!(hit.face, Face::North);
    }

    #[test]
    fn ray_out_of_range_is_none() {
        let c = VoxelCollider::new(&FlatWorld);
        assert!(
            c.raycast(
                Ray {
                    origin: Vec3::new(1.5, 0.5, 0.5),
                    dir: Vec3::X
                },
                1.0
            )
            .is_none()
        );
        assert!(
            c.raycast(
                Ray {
                    origin: Vec3::new(1.5, 0.5, 0.5),
                    dir: Vec3::ZERO
                },
                9.0
            )
            .is_none()
        );
    }

    /// Signed axes and both held buttons survive the shared wire conversion.
    #[test]
    fn quantized_controls_roundtrip() {
        for axis in -127..=127 {
            for flags in 0..4 {
                let wish = [axis, -axis];
                let input =
                    MovementInput::from_quantized(wish, flags, 0.3, -0.2);
                assert_eq!(input.to_quantized(), (wish, flags, 0.3, -0.2));
            }
        }
    }

    /// A body falls, lands, accelerates to both speed caps and jumps away from the floor.
    #[test]
    fn player_ground_movement() {
        let collider = VoxelCollider::new(&FlatWorld);
        let mut motion = PlayerMotion::builder()
            .position(Vec3::new(0., 2., 4.))
            .velocity(Vec3::ZERO)
            .on_ground(false)
            .in_water(false)
            .build();
        let dry = |_: Aabb| WaterContact::default();
        let idle = MovementInput::from_quantized([0, 0], 0, 0., 0.);
        motion.step(&collider, dry, idle, PLAYER_FIXED_DT);
        assert!(
            (motion.velocity.y - (-PlayerMotion::GRAVITY * PLAYER_FIXED_DT))
                .abs()
                < f32::EPSILON
        );
        for _ in 0..64 {
            motion.step(&collider, dry, idle, PLAYER_FIXED_DT);
        }
        assert!(motion.on_ground && motion.position.y.abs() < 0.001);
        for (flags, speed) in [
            (0, PlayerMotion::WALK_SPEED),
            (2, PlayerMotion::SPRINT_SPEED),
        ] {
            let input = MovementInput::from_quantized([127, 0], flags, 0., 0.);
            for _ in 0..32 {
                motion.step(&collider, dry, input, PLAYER_FIXED_DT);
            }
            assert_eq!(motion.velocity.x, speed);
        }
        motion.step(
            &collider,
            dry,
            MovementInput::from_quantized([0, 0], 1, 0., 0.),
            PLAYER_FIXED_DT,
        );
        assert!(!motion.on_ground);
        assert!(
            (motion.velocity.y
                - (PlayerMotion::JUMP_SPEED
                    - PlayerMotion::GRAVITY * PLAYER_FIXED_DT))
                .abs()
                < f32::EPSILON
        );
    }

    /// Only grounded movement steps onto a slab; swimmers can hop at a dry shore.
    #[test]
    fn player_steps_swims_and_hops() {
        let collider = VoxelCollider::new(&FlatWorld);
        let mut motion = PlayerMotion::builder()
            .position(Vec3::new(4.69, Sweep::SKIN, 0.5))
            .velocity(Vec3::X * 4.)
            .on_ground(true)
            .in_water(false)
            .build();
        let input = MovementInput::from_quantized([127, 0], 0, 0., 0.);
        motion.step(
            &collider,
            |_| WaterContact::default(),
            input,
            PLAYER_FIXED_DT,
        );
        assert!((motion.position.y - 0.5).abs() < 0.001);
        let water = |body: Aabb| WaterContact {
            wet: body.min.y < 0.5,
            depth: 1.,
            flow: Vec3::Z,
        };
        motion.position = Vec3::new(2.65, 0.1, 0.5);
        motion.velocity = Vec3::X;
        motion.on_ground = false;
        let swim = MovementInput::from_quantized([127, 0], 1, 0., 0.);
        motion.step(&collider, water, swim, PLAYER_FIXED_DT);
        assert!(
            motion.in_water
                && motion.velocity.y > 0.
                && motion.velocity.y < 1.
                && motion.velocity.z > 0.
        );
        for _ in 0..8 {
            if motion
                .step(&collider, water, swim, PLAYER_FIXED_DT)
                .blocked
                .x
            {
                break;
            }
        }
        assert!(
            (motion.velocity.y - (PlayerMotion::SHORE_HOP_SPEED)).abs()
                < f32::EPSILON
        );
    }
}
