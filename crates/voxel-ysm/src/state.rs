//! What an entity looks like to its animations this frame: the numbers behind `query.*`,
//! `ysm.*` and `ctrl.*`.

use glam::{Vec2, Vec3};
use typed_builder::TypedBuilder;

/// The entity's state for one frame, in YSM's units: speeds in blocks per second, angles in
/// degrees, flags as booleans.
#[derive(Clone, Copy, Debug, Default, PartialEq, TypedBuilder)]
pub struct EntityState {
    /// Seconds since the model was attached.
    #[builder(default)]
    pub life_time: f32,
    /// Seconds since the previous frame.
    #[builder(default)]
    pub delta_time: f32,
    /// Horizontal speed in blocks per second (YSM's 20 × blocks per tick).
    #[builder(default)]
    pub ground_speed: f32,
    /// Vertical speed in blocks per second, positive upward.
    #[builder(default)]
    pub vertical_speed: f32,
    /// How fast the body turns, in degrees per second.
    #[builder(default)]
    pub yaw_speed: f32,
    /// The view's pitch in degrees, positive looking up.
    #[builder(default)]
    pub head_pitch: f32,
    /// The view's yaw relative to the body in degrees, positive turning left.
    #[builder(default)]
    pub head_yaw: f32,
    /// The body's yaw in degrees.
    #[builder(default)]
    pub body_yaw: f32,
    /// The time of day from 0 to 1: midnight 0, sunrise 0.25, noon 0.5.
    #[builder(default)]
    pub time_of_day: f32,
    /// How far through the main hand's swing, from 0 to 1.
    #[builder(default)]
    pub swing_time: f32,
    /// Standing on something.
    #[builder(default)]
    pub on_ground: bool,
    /// Touching water.
    #[builder(default)]
    pub in_water: bool,
    /// Sprinting.
    #[builder(default)]
    pub sprinting: bool,
    /// Swimming: in water, off the ground and moving.
    #[builder(default)]
    pub swimming: bool,
    /// The jump key is held.
    #[builder(default)]
    pub jumping: bool,
    /// The camera looks out through this entity's eyes.
    #[builder(default)]
    pub first_person: bool,
    /// The main hand holds something.
    #[builder(default)]
    pub has_mainhand: bool,
    /// The off hand holds something.
    #[builder(default)]
    pub has_offhand: bool,
    /// The main hand is swinging.
    #[builder(default)]
    pub swinging: bool,
    /// Where the feet are in the world, in blocks.
    #[builder(default)]
    pub position: Vec3,
    /// How far the entity moved this frame, in blocks.
    #[builder(default)]
    pub position_delta: Vec3,
    /// This frame's horizontal movement along the view, as unit components: x to the right,
    /// y forward; zero while standing.
    #[builder(default)]
    pub input: Vec2,
    /// The view's yaw in degrees, in the same convention as `body_yaw`.
    #[builder(default)]
    pub view_yaw: f32,
    /// The world's game ticks since its first sunrise.
    #[builder(default)]
    pub time_stamp: f32,
}

/// Horizontal speed in blocks per second above which the entity counts as moving.
const MOVING: f32 = 0.3;

impl EntityState {
    /// The main state, first match wins: swimming, treading water, airborne, sprinting,
    /// walking, else idle.
    #[must_use]
    pub fn main_state(&self) -> MainState {
        let moving = self.ground_speed > MOVING;
        if self.in_water && !self.on_ground {
            if moving {
                MainState::Swim
            } else {
                MainState::SwimStand
            }
        } else if !self.on_ground {
            MainState::Jump
        } else if self.sprinting {
            MainState::Run
        } else if moving {
            MainState::Walk
        } else {
            MainState::Idle
        }
    }
}

/// The whole-body state YSM's main controller picks an animation by.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum MainState {
    /// Standing still.
    #[default]
    Idle,
    /// Walking on the ground.
    Walk,
    /// Sprinting on the ground.
    Run,
    /// In the air, out of water.
    Jump,
    /// Swimming through water.
    Swim,
    /// Treading water.
    SwimStand,
}

impl MainState {
    /// Every main state YSM's controller knows, in its spelling; `ctrl.<name>` reads 1 for the
    /// current one. States this game never enters are listed so models using them load
    /// cleanly.
    pub const CONTROLLER_NAMES: [&str; 23] = [
        "idle",
        "walk",
        "run",
        "jump",
        "sneak",
        "sneaking",
        "swim",
        "swim_stand",
        "fly",
        "elytra_fly",
        "sit",
        "ride",
        "ride_pig",
        "boat",
        "climb",
        "climbing",
        "ladder_up",
        "ladder_stillness",
        "ladder_down",
        "attacked",
        "death",
        "sleep",
        "riptide",
    ];

    /// Every state this game enters.
    pub const ALL: [Self; 6] = [
        Self::Idle,
        Self::Walk,
        Self::Run,
        Self::Jump,
        Self::Swim,
        Self::SwimStand,
    ];

    /// The animation and controller name of this state.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Walk => "walk",
            Self::Run => "run",
            Self::Jump => "jump",
            Self::Swim => "swim",
            Self::SwimStand => "swim_stand",
        }
    }

    /// The state named `name`, if this game has it.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.name() == name)
    }
}
