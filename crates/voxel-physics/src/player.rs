//! Shared fixed-step player locomotion.
use crate::{SolidQuery, Sweep, VoxelCollider};
use glam::{Quat, Vec2, Vec3};
use typed_builder::TypedBuilder;
use voxel_block::Aabb;

/// Player simulation steps per second.
pub use voxel_core::TICKS_PER_SECOND as PLAYER_FIXED_HZ;
/// Duration of one simulation step in seconds.
pub const PLAYER_FIXED_DT: f32 = 1.0 / PLAYER_FIXED_HZ as f32;
/// Fluid touching a body, as vanilla `updateFluidHeightAndDoFluidPushing` measures it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WaterContact {
    /// Whether a fluid surface reaches the body's bottom.
    pub wet: bool,
    /// Height of the highest touching surface above the body's bottom.
    pub depth: f32,
    /// Average flow of the touching cells, each weakened while the depth is below 0.4.
    pub flow: Vec3,
}

/// Local strafe/forward movement and held controls for one simulation step.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub struct MovementInput {
    pub wish: Vec2,
    pub jump: bool,
    pub sprint: bool,
    pub yaw: f32,
    pub pitch: f32,
}
impl MovementInput {
    /// Restores normalized axes and held buttons from a network frame.
    pub fn from_quantized(
        wish: [i8; 2],
        flags: u8,
        yaw: f32,
        pitch: f32,
    ) -> Self {
        Self::builder()
            .wish(Vec2::from_array(
                wish.map(|axis| f32::from(axis.max(-127)) / 127.0),
            ))
            .jump(flags & 1 != 0)
            .sprint(flags & 2 != 0)
            .yaw(yaw)
            .pitch(pitch)
            .build()
    }
    /// Rounds each local axis to its nearest signed wire value and packs held buttons.
    pub fn to_quantized(self) -> ([i8; 2], u8, f32, f32) {
        (
            self.wish
                .to_array()
                .map(|axis| (axis.clamp(-1.0, 1.0) * 127.0).round() as i8),
            u8::from(self.jump) | (u8::from(self.sprint) << 1),
            self.yaw,
            self.pitch,
        )
    }
}
/// Feet position, velocity and contacts at a simulation boundary.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub struct PlayerMotion {
    pub position: Vec3,
    pub velocity: Vec3,
    pub on_ground: bool,
    pub in_water: bool,
}
/// Collision displacement and blocked axes for the completed step.
pub type StepOutcome = Sweep;

impl PlayerMotion {
    /// Downward acceleration.
    pub const GRAVITY: f32 = 32.0;

    /// Fastest fall speed.
    pub const TERMINAL_SPEED: f32 = 60.0;

    /// Upward speed at jump start; reaches about 1.27 blocks.
    pub const JUMP_SPEED: f32 = 9.0;

    /// Walking speed.
    pub const WALK_SPEED: f32 = 4.3;

    /// Sprinting speed.
    pub const SPRINT_SPEED: f32 = 5.6;

    /// Maximum obstacle height a grounded player can step onto without jumping.
    pub const STEP_HEIGHT: f32 = 0.6;

    /// Horizontal acceleration on the ground.
    pub const GROUND_ACCEL: f32 = 40.0;

    /// Horizontal acceleration in the air.
    pub const AIR_ACCEL: f32 = 8.0;

    /// Half size of the player's collision box (1.8 tall, 0.6 wide).
    pub const HALF_EXTENTS: Vec3 = Vec3::new(0.3, 0.9, 0.3);

    /// Vanilla 0.8-per-tick water drag as a continuous decay rate: -ln(0.8) × 20 per second.
    pub const WATER_DRAG: f32 = 4.463;

    /// Steady swimming speed: vanilla moves before its drag, so the 0.02-per-tick stroke on a
    /// 0.98 input settles at 0.098 blocks per tick.
    pub const SWIM_SPEED: f32 = 1.96;

    /// Steady rise while jumping in water: vanilla 0.04 per tick, less its 0.005 gravity,
    /// settles at 0.175 blocks moved per tick.
    pub const SWIM_UP_SPEED: f32 = 3.5;

    /// Steady sinking speed under the vanilla 0.005-per-tick water gravity.
    pub const SINK_SPEED: f32 = 0.5;

    /// Steady drift of the vanilla 0.014-per-tick current along a full-strength flow, 0.07
    /// blocks moved per tick.
    pub const CURRENT_SPEED: f32 = 1.4;

    /// Deepest water a grounded player still jumps out of normally, vanilla 0.4.
    pub const WADE_DEPTH: f32 = 0.4;

    /// How far above a swimmer the way must be clear for a hop onto the shore.
    pub const SHORE_HOP_HEIGHT: f32 = 0.6;

    /// Upward speed of a hop out of water against a wall, vanilla 0.3 per tick.
    pub const SHORE_HOP_SPEED: f32 = 6.0;
    /// Constructs the collision box around a feet position.
    pub fn body_at(position: Vec3) -> Aabb {
        let center = position + Vec3::Y * Self::HALF_EXTENTS.y;
        Aabb {
            min: center - Self::HALF_EXTENTS,
            max: center + Self::HALF_EXTENTS,
        }
    }
    /// Returns the body's current collision box.
    pub fn body(&self) -> Aabb {
        Self::body_at(self.position)
    }
    /// Advances locomotion against solid shapes and samples fluid again above a potential shore.
    pub fn step<V: SolidQuery>(
        &mut self,
        collider: &VoxelCollider<'_, V>,
        fluid: impl Fn(Aabb) -> WaterContact,
        input: MovementInput,
        dt: f32,
    ) -> StepOutcome {
        let body = self.body();
        let water = fluid(body);
        self.in_water = water.wet;
        let v = &mut self.velocity;
        let yaw = Quat::from_rotation_y(input.yaw);
        let wish = (yaw * Vec3::new(input.wish.x, 0.0, -input.wish.y))
            .normalize_or_zero();
        // Vanilla jumps from the ground in water up to 0.4 deep, and swims up anywhere deeper.
        let wading = self.on_ground && water.depth <= Self::WADE_DEPTH;
        let mut vertical_step = None;
        if water.wet && !(input.jump && wading) {
            // A jump launched from shallow water follows the dry ballistic arc.
            // Vanilla travel in water: a 0.8 drag per tick pulls the velocity toward a slow
            // stroke, a gentle sink or a rise while jumping, plus the current.
            let rise = if input.jump && !wading {
                Self::SWIM_UP_SPEED
            } else {
                -Self::SINK_SPEED
            };
            let target = wish * Self::SWIM_SPEED
                + Vec3::Y * rise
                + water.flow * Self::CURRENT_SPEED;
            *v += (target - *v) * (1.0 - (-Self::WATER_DRAG * dt).exp());
        } else {
            // Horizontal: approach the wished velocity in yaw space.
            let speed = if input.sprint {
                Self::SPRINT_SPEED
            } else {
                Self::WALK_SPEED
            };
            let target = wish * speed;
            let accel = if self.on_ground {
                Self::GROUND_ACCEL
            } else {
                Self::AIR_ACCEL
            };
            let horizontal = Vec2::new(v.x, v.z)
                .move_towards(Vec2::new(target.x, target.z), accel * dt);
            v.x = horizontal.x;
            v.z = horizontal.y;
            // Apply the jump impulse at the start of the step. Integrate the
            // parabolic segment up to terminal velocity, then coast. Using the
            // end velocity for the whole step changes jump height with tick rate.
            let initial = if self.on_ground && input.jump {
                Self::JUMP_SPEED
            } else {
                v.y.max(-Self::TERMINAL_SPEED)
            };
            let accelerated = ((initial + Self::TERMINAL_SPEED)
                / Self::GRAVITY)
                .clamp(0., dt);
            v.y = (initial - Self::GRAVITY * dt).max(-Self::TERMINAL_SPEED);
            vertical_step = Some(
                (initial + v.y) * 0.5 * accelerated + v.y * (dt - accelerated),
            );
        }
        let falling = v.y <= 0.0;
        let mut delta = *v * dt;
        if let Some(dy) = vertical_step {
            delta.y = dy;
        }
        let sweep = if self.on_ground && falling {
            collider.sweep_with_step(body, delta, Self::STEP_HEIGHT)
        } else {
            collider.sweep(body, delta)
        };
        if sweep.blocked.x {
            v.x = 0.0;
        }
        if sweep.blocked.y {
            v.y = 0.0;
        }
        if sweep.blocked.z {
            v.z = 0.0;
        }
        // Vanilla hops a swimmer pressing into a wall when the space a step higher is clear
        // of blocks and water, which lifts it onto a one-block shore.
        if water.wet && (sweep.blocked.x || sweep.blocked.z) {
            let raised = body.translated(Vec3::new(
                v.x * dt,
                Self::SHORE_HOP_HEIGHT + v.y * dt,
                v.z * dt,
            ));
            if collider.separation(raised) == Some(Vec3::ZERO)
                && !fluid(raised).wet
            {
                v.y = Self::SHORE_HOP_SPEED;
            }
        }
        self.on_ground = sweep.blocked.y && falling;
        self.position += sweep.delta;
        sweep
    }
}
