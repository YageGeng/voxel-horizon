//! Block targeting, breaking and placing.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_assets::Hotbar;
use voxel_block::{Aabb, BlockId, BlockRegistry};
use voxel_physics::{Ray, RayHit, VoxelCollider};
use voxel_world::{ReadVoxels, VoxelReader, VoxelWorld};

use crate::{CameraMode, HotbarSelection, PhysicsPos, Player, PlayerCamera};

/// The block under the crosshair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
pub struct Target(pub Option<RayHit>);

impl Target {
    /// How far the player can reach, in blocks.
    pub const REACH: f32 = 5.0;
}

/// Mouse, target and cursor state for click handling.
#[derive(SystemParam)]
pub(crate) struct Clicks<'w, 's> {
    mouse: Res<'w, ButtonInput<MouseButton>>,
    target: Res<'w, Target>,
    mode: Res<'w, CameraMode>,
    cursor: Query<'w, 's, &'static CursorOptions, With<PrimaryWindow>>,
}

impl Clicks<'_, '_> {
    /// The targeted block if `button` was just clicked while playing
    /// with a captured cursor (the capturing click itself is ignored,
    /// because the cursor is captured only after interaction runs).
    fn clicked(&self, button: MouseButton) -> Option<RayHit> {
        let captured = self
            .cursor
            .iter()
            .next()
            .is_none_or(|c| c.grab_mode != CursorGrabMode::None);
        let active = *self.mode == CameraMode::Player && captured;
        (active && self.mouse.just_pressed(button))
            .then_some(self.target.0)
            .flatten()
    }
}

impl Target {
    /// Casts the view ray from the first-person camera.
    pub(crate) fn update(
        mode: Res<'_, CameraMode>,
        cameras: Query<'_, '_, &GlobalTransform, With<PlayerCamera>>,
        world: VoxelReader<'_, '_>,
        mut target: ResMut<'_, Target>,
    ) {
        let hit = cameras
            .iter()
            .next()
            .filter(|_| *mode == CameraMode::Player)
            .and_then(|eye| {
                let view = world.view();
                let ray = Ray {
                    origin: eye.translation(),
                    dir: eye.forward().into(),
                };
                VoxelCollider::new(&view).raycast(ray, Target::REACH)
            });
        target.set_if_neq(Target(hit));
    }

    /// Outlines the selection boxes of the targeted block.
    pub(crate) fn draw(
        target: Res<'_, Target>,
        world: VoxelReader<'_, '_>,
        mut gizmos: Gizmos<'_, '_>,
    ) {
        let Some(hit) = target.0 else {
            return;
        };
        let Some(id) = world.block(hit.cell) else {
            return;
        };
        for b in &world.registry().state(id).selection {
            let b = b.translated(hit.cell.as_vec3());
            let size = b.max - b.min + Vec3::splat(0.004);
            let center = (b.min + b.max) * 0.5;
            gizmos.cube(
                Transform::from_translation(center).with_scale(size),
                Color::srgb(0.05, 0.05, 0.05),
            );
        }
    }

    /// Left click removes the targeted block.
    pub(crate) fn break_block(
        clicks: Clicks<'_, '_>,
        mut world: VoxelWorld<'_, '_>,
    ) {
        let Some(hit) = clicks.clicked(MouseButton::Left) else {
            return;
        };
        if let Err(err) = world.set_block(hit.cell, BlockId::AIR) {
            tracing::debug!("break at {} failed: {}", hit.cell, err);
        }
    }

    /// Right click places the selected hotbar block against the targeted
    /// face, oriented by the placement rules, unless it would overlap the
    /// player or replace a solid block.
    pub(crate) fn place_block(
        clicks: Clicks<'_, '_>,
        hotbar: Res<'_, Hotbar>,
        selection: Res<'_, HotbarSelection>,
        players: Query<'_, '_, &PhysicsPos, With<Player>>,
        cameras: Query<'_, '_, &GlobalTransform, With<PlayerCamera>>,
        mut world: VoxelWorld<'_, '_>,
    ) {
        let Some(hit) = clicks.clicked(MouseButton::Right) else {
            return;
        };
        let Some(&block) = hotbar.0.get(selection.0) else {
            return;
        };
        let look = cameras
            .iter()
            .next()
            .map_or(Vec3::NEG_Z, |c| c.forward().into());
        let placement = Placement::new(world.registry(), hit, block, look);
        if placement.replaces_solid(&world) {
            return;
        }
        if placement
            .overlaps(world.registry(), players.iter().map(PhysicsPos::body))
        {
            tracing::debug!(
                "placement at {} blocked by player",
                placement.cell
            );
            return;
        }
        if let Err(err) = world.set_block(placement.cell, placement.state) {
            tracing::debug!("place at {} failed: {}", placement.cell, err);
        }
    }
}

/// A block about to be placed: where, and in which state.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    /// Cell in front of the clicked face.
    cell: IVec3,
    /// State chosen by the block's placement rules.
    state: BlockId,
}

impl Placement {
    /// Placement of `block` against the clicked face of `hit`, oriented
    /// for a player looking along `look`.
    fn new(
        registry: &BlockRegistry,
        hit: RayHit,
        block: u16,
        look: Vec3,
    ) -> Self {
        Self {
            cell: hit.cell + hit.face.normal(),
            state: registry.placement_state(block, hit.face, look),
        }
    }

    /// Whether a solid block already occupies the cell (fluids and
    /// plants may be replaced).
    fn replaces_solid(&self, world: &VoxelWorld<'_, '_>) -> bool {
        world
            .block(self.cell)
            .is_some_and(|id| world.registry().state(id).solid)
    }

    /// Whether the placed block would intersect any of `bodies`.
    fn overlaps(
        &self,
        registry: &BlockRegistry,
        mut bodies: impl Iterator<Item = Aabb>,
    ) -> bool {
        let boxes = &registry.state(self.state).collision;
        bodies.any(|body| {
            boxes
                .iter()
                .any(|b| b.translated(self.cell.as_vec3()).intersects(&body))
        })
    }
}
