//! Straight camera travel tests collision shapes, including shapes owned by the cell below.
use std::cell::Cell;

use glam::{IVec3, Vec3};
use voxel_block::Aabb;
use voxel_physics::{Ray, SolidQuery, Sweep, VoxelCollider};

const GATE: Aabb = Aabb {
    min: Vec3::new(0., 0., 0.375),
    max: Vec3::new(1., 1.5, 0.625),
};

/// Sparse collision shapes and the number of terrain lookups used to find them.
#[derive(Default)]
struct Obstacles<'a> {
    boxes: &'a [(IVec3, Aabb)],
    lookups: Cell<usize>,
}

impl SolidQuery for Obstacles<'_> {
    /// Counts empty cells as well because they still require a terrain lookup.
    fn collision_boxes(&self, cell: IVec3) -> &[Aabb] {
        self.lookups.set(self.lookups.get() + 1);
        self.boxes
            .iter()
            .find(|(owner, _)| *owner == cell)
            .map_or(&[], |(_, shape)| std::slice::from_ref(shape))
    }

    /// Selection geometry must have no effect on camera clearance.
    fn selection_boxes(&self, _: IVec3) -> &[Aabb] {
        &[Aabb::FULL]
    }
}

/// A diagonal cast keeps the lens on its axis and leaves room for its near plane.
#[test]
fn diagonal_lens_stops_at_overhanging_gate() {
    let obstacles = Obstacles {
        boxes: &[(IVec3::new(2, 0, 2), GATE)],
        ..Default::default()
    };
    let collider = VoxelCollider::new(&obstacles);
    let ray = Ray {
        origin: Vec3::new(0., 1.55, 0.),
        dir: Vec3::new(1., 0., 1.),
    };
    let distance = collider.clearance(ray, 4., 0.1);
    assert!((distance - 2.275 * 2_f32.sqrt()).abs() < 0.001);
    assert_eq!(
        collider.clearance(
            Ray {
                origin: ray.origin + Vec3::Y,
                ..ray
            },
            4.,
            0.1
        ),
        4.
    );
}

/// The radius can overlap successive layers, so the first actual hit may be farther away.
#[test]
fn overlapping_layers_choose_the_nearest_contact() {
    let late_contact = Aabb {
        min: Vec3::new(0., 0., 0.99),
        max: Vec3::ONE,
    };
    let obstacles = Obstacles {
        boxes: &[
            (IVec3::new(0, 0, 1), late_contact),
            (IVec3::new(1, 0, 1), Aabb::FULL),
        ],
        ..Default::default()
    };
    let ray = Ray {
        origin: Vec3::new(0., 0.5, 0.7),
        dir: Vec3::new(1., 0., 0.9),
    };
    // The first layer is grazed at x = 1.156, but the second already touches at x = 0.75.
    let travel = VoxelCollider::new(&obstacles).clearance(ray, 4.5, 0.25);
    assert!((travel - (0.75 * ray.dir.length() - Sweep::SKIN)).abs() < 1e-5);
}

/// A near obstruction must cut off world lookups even when the cast is much longer.
#[test]
fn near_wall_stops_later_world_queries() {
    let obstacle = Obstacles {
        boxes: &[(IVec3::ONE, Aabb::FULL)],
        ..Default::default()
    };
    let ray = Ray {
        origin: Vec3::splat(0.5),
        dir: Vec3::ONE,
    };
    for length in [4.5, 24.] {
        obstacle.lookups.set(0);
        let travel = VoxelCollider::new(&obstacle).clearance(ray, length, 0.15);
        assert!((travel - (0.35 * 3_f32.sqrt() - Sweep::SKIN)).abs() < 1e-5);
        let lookups = obstacle.lookups.get();
        assert!(
            lookups <= 24,
            "{length} blocks required {lookups} terrain lookups"
        );
    }
}

/// A diagonal cast through empty space must stay close to the swept lens.
#[test]
fn open_diagonals_only_query_the_camera_corridor() {
    let obstacle = Obstacles::default();
    let ray = Ray {
        origin: Vec3::splat(0.5),
        dir: Vec3::ONE,
    };
    for (length, budget) in [(4.5, 40), (24., 170)] {
        obstacle.lookups.set(0);
        let travel = VoxelCollider::new(&obstacle).clearance(ray, length, 0.15);
        assert_eq!(travel, length);
        let lookups = obstacle.lookups.get();
        assert!(
            lookups <= budget,
            "{length} blocks required {lookups} terrain lookups"
        );
    }
}

/// Compare each possible single blocker with the original whole-sweep box test.
#[test]
fn individual_boxes_match_exhaustive_clearance() {
    // Exact integer and half-integer boundaries exercise grazing contacts in
    // both travel directions, including a descending lens approaching a fence.
    for origin in [Vec3::new(-2.25, -0.25, -1.75), Vec3::new(0., 1.5, 0.5)] {
        for direction in [
            Vec3::ONE,
            -Vec3::ONE,
            Vec3::new(1., 0., 1.),
            Vec3::new(-0.4, -1., 0.6),
            Vec3::new(0.1, 1., -0.8),
            Vec3::new(0., -0.3, -1.),
            Vec3::X,
            Vec3::NEG_Y,
        ] {
            let ray = Ray {
                origin,
                dir: direction,
            };
            let unit = ray.normalized().expect("nonzero test direction");
            for radius in [0.125, 0.5, 1.25] {
                let extent = Vec3::splat(radius);
                let lens = Aabb {
                    min: origin - extent,
                    max: origin + extent,
                };
                let length = 4.5;
                let bounds = lens.union(&lens.translated(unit.dir * length));
                for owner in bounds.collision_cells() {
                    for shape in [Aabb::FULL, GATE] {
                        let obstacle = Obstacles {
                            boxes: &[(owner, shape)],
                            ..Default::default()
                        };
                        let world = shape.translated(owner.as_vec3());
                        let expected = unit
                            .enter(&Aabb {
                                min: world.min - extent,
                                max: world.max + extent,
                            })
                            .map_or(length, |(hit, _)| {
                                (hit - Sweep::SKIN).clamp(0., length)
                            });
                        let actual = VoxelCollider::new(&obstacle)
                            .clearance(ray, length, radius);
                        assert_eq!(
                            actual, expected,
                            "{ray:?}, radius {radius}, owner {owner}, box {shape:?}"
                        );
                    }
                }
            }
        }
    }
}
