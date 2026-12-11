//! The `query.*`, `ysm.*`, `ctrl.*` and `math.*` names this runtime answers.

use std::sync::Arc;

use super::{CtrlView, Env, Value};
use crate::{EntityState, MainState};

/// Game ticks in a second.
const TICKS: f32 = 20.;

/// Health and food of a player at full strength: this game has neither yet.
const FULL: f32 = 20.;

/// A value read from the entity's state or the animation being sampled.
#[derive(Clone, Copy, Debug)]
pub(super) enum Builtin {
    /// `q.anim_time`: the sampled animation's local time.
    AnimTime,
    /// The real frame rate, independent of the simulation clock.
    FrameRate,
    /// A field of [`EntityState`].
    State(fn(&EntityState) -> f32),
    /// `ctrl.<state>`: 1 while the main state is this one; `None` for states this game never
    /// enters.
    Ctrl(Option<MainState>),
    /// `ysm.texture_name`: the texture shown.
    Texture,
    /// A flag of the running controller's playback.
    Playback(fn(&CtrlView) -> bool),
}

impl Builtin {
    /// The builtin value called `name` (lowercased, `query.` already shortened to `q.`).
    pub(super) fn resolve(name: &str) -> Option<Self> {
        let ctrl: Option<fn(&CtrlView) -> bool> = match name {
            "q.all_animations_finished" => Some(|c| c.all_finished),
            "q.any_animation_finished" => Some(|c| c.any_finished),
            "ctrl.playing_extra_animation" => Some(|c| c.extra_playing),
            _ => None,
        };
        if let Some(read) = ctrl {
            return Some(Self::Playback(read));
        }
        if let Some(state) = name.strip_prefix("ctrl.") {
            return MainState::CONTROLLER_NAMES
                .contains(&state)
                .then(|| Self::Ctrl(MainState::from_name(state)));
        }
        let read: fn(&EntityState) -> f32 = match name {
            "q.anim_time" => return Some(Self::AnimTime),
            "ysm.texture_name" => return Some(Self::Texture),
            "q.life_time" => |s| s.life_time,
            "q.delta_time" | "ysm.time_delta" => |s| s.delta_time,
            "ysm.fps" => return Some(Self::FrameRate),
            "q.ground_speed" | "ysm.ground_speed2" => |s| s.ground_speed,
            "q.vertical_speed" => |s| s.vertical_speed,
            "q.yaw_speed" => |s| s.yaw_speed,
            "q.time_of_day" => |s| s.time_of_day,
            // YSM's head_x_rotation reads the yaw and head_y_rotation the pitch.
            "q.head_x_rotation" | "ysm.head_yaw" => |s| s.head_yaw,
            "q.head_y_rotation" | "ysm.head_pitch" => |s| s.head_pitch,
            "q.body_y_rotation" => |s| s.body_yaw,
            "ysm.swing_time" | "ysm.attack_time" => |s| s.swing_time,
            "q.is_on_ground" => |s| f32::from(s.on_ground),
            "q.is_in_water" => |s| f32::from(s.in_water),
            "q.is_sprinting" => |s| f32::from(s.sprinting),
            "q.is_swimming" => |s| f32::from(s.swimming),
            "q.is_jumping" => |s| f32::from(s.jumping),
            "q.is_first_person" => |s| f32::from(s.first_person),
            "ysm.has_mainhand" => |s| f32::from(s.has_mainhand),
            "ysm.has_offhand" => |s| f32::from(s.has_offhand),
            "ysm.swinging" => |s| f32::from(s.swinging),
            "ysm.is_player" => |_| 1.,
            "q.eye_target_y_rotation" => |s| s.view_yaw,
            "q.eye_target_x_rotation" => |s| s.head_pitch,
            "q.time_stamp" => |s| s.time_stamp,
            "ysm.input_horizontal" => |s| s.input.x,
            "ysm.input_vertical" => |s| s.input.y,
            // YSM blinks for the last 5 ticks of every 90.
            "ysm.is_close_eyes" => {
                |s| f32::from((s.life_time * TICKS).rem_euclid(90.) > 85.)
            },
            // No hunger, health, armour or sneaking in this game yet.
            "ysm.food_level" | "q.health" | "q.max_health" => |_| FULL,
            "ysm.armor_value"
            | "ysm.has_helmet"
            | "ysm.has_chest_plate"
            | "ysm.has_leggings"
            | "ysm.has_boots"
            | "ysm.has_elytra"
            | "q.is_sneaking" => |_| 0.,
            // No elytra in this game.
            "ysm.elytra_rot_x" | "ysm.elytra_rot_y" | "ysm.elytra_rot_z" => {
                |_| 0.
            },
            _ => return None,
        };
        Some(Self::State(read))
    }

    /// The value in `env`: its entity's state, main state, sampled time or texture.
    pub(super) fn value(self, env: &Env<'_>) -> Value {
        match self {
            Self::AnimTime => Value::Number(env.anim_time),
            Self::FrameRate => Value::Number(match env.render_dt.recip() {
                fps if fps.is_finite() && fps > 0. => fps,
                _ => 0.,
            }),
            Self::State(read) => Value::Number(read(env.state)),
            Self::Ctrl(ctrl) => Value::from(ctrl == Some(env.main)),
            Self::Playback(read) => Value::from(read(&env.ctrl)),
            Self::Texture => env
                .texture
                .map_or(Value::Unset, |name| Value::Text(Arc::clone(name))),
        }
    }
}

/// A function call this runtime evaluates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Function {
    /// A `math.*` function.
    Math(Math),
    PlaySound,
    StopSound,
    StopAllSounds,
    /// `ysm.first_order`/`ysm.second_order` whose name is not a string literal: no system
    /// can be told apart, so the input (the second argument) passes through, as on a
    /// system's first frame.
    Passthrough,
    /// A side effect this runtime does not perform (particles and bone colours), or
    /// a test that never holds here (`q.is_item_name_any`: no vanilla items): 0.
    Inert,
    /// `q.position(axis)`: the entity's position on axis 0, 1 or 2.
    Position,
    /// `q.position_delta(axis)`: how far it moved this frame on axis 0, 1 or 2.
    PositionDelta,
}

/// The `math.*` functions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Math {
    Abs,
    Acos,
    Asin,
    Atan,
    Atan2,
    Ceil,
    Clamp,
    Cos,
    DieRoll,
    DieRollInteger,
    Exp,
    Floor,
    HermiteBlend,
    Lerp,
    LerpRotate,
    Ln,
    Max,
    Min,
    MinAngle,
    Mod,
    Pow,
    Random,
    RandomInteger,
    Round,
    Sin,
    Sqrt,
    Trunc,
}

impl Function {
    /// The function called `name`, if this runtime knows it.
    pub(super) fn resolve(name: &str) -> Option<Self> {
        if let Some(math) = name.strip_prefix("math.") {
            return Math::resolve(math).map(Self::Math);
        }
        match name {
            "ysm.first_order" | "ysm.second_order" => Some(Self::Passthrough),
            "q.position" => Some(Self::Position),
            "q.position_delta" => Some(Self::PositionDelta),
            "q.is_item_name_any" => Some(Self::Inert),
            "ysm.play_sound" => Some(Self::PlaySound),
            "ysm.stop_sound" => Some(Self::StopSound),
            "ysm.stop_all_sounds" => Some(Self::StopAllSounds),
            "ysm.particle"
            | "ysm.abs_particle"
            | "ysm.sync"
            | "ysm.bone_color"
            | "ysm.bone_glow"
            | "ysm.bone_transparency"
            | "ysm.bone_pivot_abs" => Some(Self::Inert),
            _ => None,
        }
    }
}

impl Math {
    /// The `math.<name>` function.
    fn resolve(name: &str) -> Option<Self> {
        Some(match name {
            "abs" => Self::Abs,
            "acos" => Self::Acos,
            "asin" => Self::Asin,
            "atan" => Self::Atan,
            "atan2" => Self::Atan2,
            "ceil" => Self::Ceil,
            "clamp" => Self::Clamp,
            "cos" => Self::Cos,
            "die_roll" => Self::DieRoll,
            "die_roll_integer" => Self::DieRollInteger,
            "exp" => Self::Exp,
            "floor" => Self::Floor,
            "hermite_blend" => Self::HermiteBlend,
            "lerp" => Self::Lerp,
            "lerprotate" => Self::LerpRotate,
            "ln" => Self::Ln,
            "max" => Self::Max,
            "min" => Self::Min,
            "min_angle" => Self::MinAngle,
            "mod" => Self::Mod,
            "pow" => Self::Pow,
            "random" => Self::Random,
            "random_integer" | "randomi" => Self::RandomInteger,
            "round" => Self::Round,
            "sin" => Self::Sin,
            "sqrt" => Self::Sqrt,
            "trunc" => Self::Trunc,
            _ => return None,
        })
    }

    /// Applies the function to `args` (missing arguments read 0); trigonometry is in degrees.
    pub(super) fn apply(self, args: &[f32], rng: &mut fastrand::Rng) -> f32 {
        let arg = |i: usize| args.get(i).copied().unwrap_or(0.);
        let (a, b, c) = (arg(0), arg(1), arg(2));
        // An angle wrapped into [-180, 180) degrees.
        let wrap = |angle: f32| (angle + 180.).rem_euclid(360.) - 180.;
        // A uniform value in [lo, hi), ordered either way.
        let mut uniform = |lo: f32, hi: f32| lo + (hi - lo) * rng.f32();
        match self {
            Self::Abs => a.abs(),
            Self::Acos => a.acos().to_degrees(),
            Self::Asin => a.asin().to_degrees(),
            Self::Atan => a.atan().to_degrees(),
            Self::Atan2 => a.atan2(b).to_degrees(),
            Self::Ceil => a.ceil(),
            Self::Clamp => a.max(b).min(c),
            Self::Cos => a.to_radians().cos(),
            Self::DieRoll => {
                (0..(a.round() as i32).max(0)).map(|_| uniform(b, c)).sum()
            },
            Self::DieRollInteger => (0..(a.round() as i32).max(0))
                .map(|_| uniform(b, c + 1.).floor())
                .sum(),
            Self::Exp => a.exp(),
            Self::Floor => a.floor(),
            Self::HermiteBlend => 3. * a * a - 2. * a * a * a,
            Self::Lerp => a + (b - a) * c,
            Self::LerpRotate => a + wrap(b - a) * c,
            Self::Ln => a.ln(),
            Self::Max => a.max(b),
            Self::Min => a.min(b),
            Self::MinAngle => wrap(a),
            Self::Mod => a % b,
            Self::Pow => a.powf(b),
            Self::Random => uniform(a, b),
            Self::RandomInteger => uniform(a, b + 1.).floor(),
            Self::Round => a.round(),
            Self::Sin => a.to_radians().sin(),
            Self::Sqrt => a.sqrt(),
            Self::Trunc => a.trunc(),
        }
    }
}
