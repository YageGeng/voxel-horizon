//! Chooses what the avatar plays from the player's state: one movement animation for the
//! whole body and upper-body actions layered over it by rank.

use bevy::prelude::*;
use typed_builder::TypedBuilder;
use voxel_assets::ItemRegistry;
use voxel_block::BlockRegistry;
use voxel_inventory::Item;

use super::Hand;
use super::motion::Gesture;
use crate::Player;

/// Horizontal speed below which the body counts as standing, in blocks per second.
const STILL: f32 = 0.3;

/// The slowest movement playback, as a fraction of the authored pace.
const MIN_PACE: f32 = 0.5;

/// The fastest movement playback, as a fraction of the authored pace.
const MAX_PACE: f32 = 1.5;

/// How long a landing plays, in seconds.
const LANDING_TIME: f32 = 0.2;

/// The shortest time in the air that ends in a landing, in seconds.
const MIN_FALL_TIME: f32 = 0.4;

/// The stroke each tool swings, by the block tag the tool mines. A new tool class is one row
/// here plus its animation in `tools/texgen/poses.py`.
const STROKES: [(&str, &str); 3] = [
    ("horizon:mineable/pickaxe", "pickaxe"),
    ("horizon:mineable/axe", "axechop"),
    ("horizon:mineable/shovel", "shoveldig"),
];

/// The stroke of a bare hand, an item that is not a tool, or a tool without its own stroke.
const BARE_STROKE: &str = "breakhand";

/// An upper-body action: its animation code and, for swings and gestures, the phase to show.
pub(crate) type Action = (&'static str, Option<f32>);

/// What a hand holds, as far as the animations care.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum HeldPose {
    /// Nothing.
    #[default]
    Empty,
    /// A block or any other item that is not a tool.
    Item,
    /// A tool, with the stroke it swings.
    Tool(&'static str),
}

impl HeldPose {
    /// Classifies `item`: a tool swings the stroke of the block tag it mines.
    pub(super) fn of(
        items: &ItemRegistry,
        blocks: &BlockRegistry,
        item: Option<Item>,
    ) -> Self {
        let Some(def) = item.and_then(|item| items.get(item)) else {
            return Self::Empty;
        };
        let Some(tool) = def.tool else {
            return Self::Item;
        };
        let mines = |tag: &str| {
            tag.parse().ok().and_then(|tag| blocks.tag(&tag))
                == Some(tool.blocks)
        };
        let stroke = STROKES
            .iter()
            .find(|(tag, _)| mines(tag))
            .map_or(BARE_STROKE, |&(_, stroke)| stroke);
        Self::Tool(stroke)
    }

    /// The stroke a swing plays with this in hand.
    fn stroke(self) -> &'static str {
        match self {
            Self::Tool(stroke) => stroke,
            Self::Empty | Self::Item => BARE_STROKE,
        }
    }

    /// How `hand` carries this when nothing else is going on; an empty hand adds no action.
    fn carry(self, hand: Hand) -> Option<&'static str> {
        match (self, hand) {
            (Self::Empty, _) => None,
            (Self::Item, Hand::Main) => Some("holdblock"),
            (Self::Item, Hand::Off) => Some("holdblock_l"),
            (Self::Tool(_), Hand::Main) => Some("helditemready"),
            (Self::Tool(_), Hand::Off) => Some("helditemready_l"),
        }
    }
}

/// The held item's [`HeldPose`], recomputed only when the item or the registries change.
#[derive(Debug, Default)]
pub(super) struct HeldCache(Option<(Option<Item>, HeldPose)>);

impl HeldCache {
    /// The pose of `item`, classified again only when it differs from the cached item's or
    /// the registries were reloaded.
    pub(super) fn pose(
        &mut self,
        items: &Res<'_, voxel_assets::Items>,
        blocks: &Res<'_, voxel_assets::Blocks>,
        item: Option<Item>,
    ) -> HeldPose {
        match self.0 {
            Some((cached, pose))
                if cached == item
                    && !items.is_changed()
                    && !blocks.is_changed() =>
            {
                pose
            },
            _ => {
                let pose = HeldPose::of(&items.0, &blocks.0, item);
                self.0 = Some((item, pose));
                pose
            },
        }
    }
}

/// Everything the choice depends on, gathered once per frame.
#[derive(Clone, Copy, Debug, TypedBuilder)]
pub(super) struct AvatarInputs {
    /// Standing on something.
    pub on_ground: bool,
    /// Touching water.
    pub in_water: bool,
    /// Body velocity in blocks per second.
    pub velocity: Vec3,
    /// Sprint held.
    pub sprint: bool,
    /// Seconds spent in the air before the latest landing (or so far, while airborne).
    pub airborne_for: f32,
    /// Seconds since the latest landing.
    pub landed_ago: f32,
    /// The mining swing's phase, if one is under way.
    #[builder(default)]
    pub swing: Option<f32>,
    /// The gesture under way, the hand making it and its phase.
    #[builder(default)]
    pub gesture: Option<(Gesture, Hand, f32)>,
    /// An action another system, such as knapping, holds both arms in, over every other.
    #[builder(default)]
    pub arms: Option<Action>,
    /// What the main (right) hand holds.
    pub main_held: HeldPose,
    /// What the off (left) hand holds.
    pub off_held: HeldPose,
}

/// A chosen movement animation and how it plays.
struct Locomotion {
    /// The animation's code.
    code: &'static str,
    /// Its playback speed.
    speed: f32,
    /// A fixed time to show instead of free playback (a landing in progress).
    time: Option<f32>,
}

impl AvatarInputs {
    /// The movement animation: water, then air, then a landing, then the ground speed.
    fn locomotion(&self) -> Locomotion {
        let speed = self.velocity.xz().length();
        let pace =
            |reference: f32| (speed / reference).clamp(MIN_PACE, MAX_PACE);
        let (code, speed, time) = if self.in_water && !self.on_ground {
            if speed > STILL {
                ("swim", pace(Player::SWIM_SPEED), None)
            } else {
                ("swimidle", 1., None)
            }
        } else if !self.on_ground {
            (if self.velocity.y > 0. { "jump" } else { "fall" }, 1., None)
        } else if self.landed_ago < LANDING_TIME
            && self.airborne_for >= MIN_FALL_TIME
        {
            ("land", 1., Some(self.landed_ago))
        } else if speed < STILL {
            ("idle", 1., None)
        } else if self.sprint {
            ("sprint", pace(Player::SPRINT_SPEED), None)
        } else {
            ("walk", pace(Player::WALK_SPEED), None)
        };
        Locomotion { code, speed, time }
    }

    /// The upper-body actions by rank, highest first: the main hand's swing or gesture, the
    /// off hand's gesture, then each hand's carry. A higher rank takes the body groups it
    /// drives before a lower one, so a swing moves both arms over the off hand's carry.
    fn actions(&self) -> [Option<Action>; 4] {
        if let Some(arms) = self.arms {
            return [Some(arms), None, None, None];
        }
        let gesture = |hand: Hand| {
            self.gesture.filter(|&(_, by, _)| by == hand).map(
                |(gesture, _, phase)| {
                    let code = match (gesture, hand) {
                        (Gesture::Place, Hand::Main) => "placeblock",
                        (Gesture::Interact, Hand::Main) => "interact",
                        // The left arm reaches the same way for either gesture.
                        (_, Hand::Off) => "placeblock_l",
                    };
                    (code, Some(phase))
                },
            )
        };
        let swing = self
            .swing
            .map(|phase| (self.main_held.stroke(), Some(phase)));
        let carry = |held: HeldPose, hand| held.carry(hand).map(|c| (c, None));
        [
            swing.or_else(|| gesture(Hand::Main)),
            gesture(Hand::Off),
            carry(self.main_held, Hand::Main),
            carry(self.off_held, Hand::Off),
        ]
    }
}

/// The animations to play this frame.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub(super) struct AvatarState {
    /// The whole-body movement animation.
    pub locomotion: &'static str,
    /// Its playback speed.
    pub locomotion_speed: f32,
    /// A fixed time to show instead of free playback (a landing in progress).
    #[builder(default)]
    pub locomotion_time: Option<f32>,
    /// The upper-body actions, indexed by rank: 0 the main hand's swing or gesture, 1 the
    /// off hand's gesture, 2 the main hand's carry and 3 the off hand's.
    #[builder(default)]
    pub actions: [Option<Action>; 4],
}

impl From<&AvatarInputs> for AvatarState {
    /// Picks the movement and the action for `inputs`.
    fn from(inputs: &AvatarInputs) -> Self {
        let locomotion = inputs.locomotion();
        Self::builder()
            .locomotion(locomotion.code)
            .locomotion_speed(locomotion.speed)
            .locomotion_time(locomotion.time)
            .actions(inputs.actions())
            .build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inputs of a player standing still on the ground with an empty hand.
    fn standing() -> AvatarInputs {
        AvatarInputs::builder()
            .on_ground(true)
            .in_water(false)
            .velocity(Vec3::ZERO)
            .sprint(false)
            .airborne_for(0.)
            .landed_ago(10.)
            .main_held(HeldPose::Empty)
            .off_held(HeldPose::Empty)
            .build()
    }

    /// The movement animation chosen for `inputs`.
    fn moving(inputs: &AvatarInputs) -> &'static str {
        AvatarState::from(inputs).locomotion
    }

    /// Wading on the ground walks; only deep, unsupported water swims.
    #[test]
    fn wading_on_ground_walks_not_swims() {
        let wading = AvatarInputs {
            in_water: true,
            velocity: Vec3::X * 2.,
            ..standing()
        };
        assert_eq!(moving(&wading), "walk");
    }

    /// Off the ground in water the player swims, or treads water when slow.
    #[test]
    fn deep_water_swims() {
        let base = AvatarInputs {
            in_water: true,
            on_ground: false,
            ..standing()
        };
        assert_eq!(
            moving(&AvatarInputs {
                velocity: Vec3::X,
                ..base
            }),
            "swim"
        );
        assert_eq!(moving(&base), "swimidle");
    }

    /// Rising through the air jumps.
    #[test]
    fn airborne_rising_jumps() {
        let up = AvatarInputs {
            on_ground: false,
            velocity: Vec3::Y * 5.,
            ..standing()
        };
        assert_eq!(moving(&up), "jump");
    }

    /// Falling through the air falls.
    #[test]
    fn airborne_falling_falls() {
        let down = AvatarInputs {
            on_ground: false,
            velocity: Vec3::NEG_Y * 5.,
            ..standing()
        };
        assert_eq!(moving(&down), "fall");
    }

    /// Only a real fall lands; a short hop goes straight back to standing.
    #[test]
    fn short_hop_skips_land() {
        let hop = AvatarInputs {
            airborne_for: 0.2,
            landed_ago: 0.05,
            ..standing()
        };
        assert_eq!(moving(&hop), "idle");
        let drop = AvatarInputs {
            airborne_for: 0.6,
            landed_ago: 0.05,
            ..standing()
        };
        let state = AvatarState::from(&drop);
        assert_eq!(state.locomotion, "land");
        assert_eq!(state.locomotion_time, Some(0.05));
    }

    /// Walking and sprinting follow the ground speed, clamped against teleports.
    #[test]
    fn teleport_speed_is_clamped() {
        let fast = AvatarInputs {
            velocity: Vec3::X * 500.,
            ..standing()
        };
        assert_eq!(AvatarState::from(&fast).locomotion_speed, 1.5);
        let slow = AvatarInputs {
            velocity: Vec3::X * 0.5,
            ..standing()
        };
        assert_eq!(AvatarState::from(&slow).locomotion_speed, 0.5);
        let sprint = AvatarInputs {
            velocity: Vec3::X * 5.6,
            sprint: true,
            ..standing()
        };
        let state = AvatarState::from(&sprint);
        assert_eq!(state.locomotion, "sprint");
        assert!((state.locomotion_speed - 1.).abs() < 1e-6);
    }

    /// A swing plays the held tool's stroke at the swing's phase; the hand alone breaks.
    #[test]
    fn swing_picks_tool_clip() {
        for (held, clip) in [
            (HeldPose::Tool("pickaxe"), "pickaxe"),
            (HeldPose::Tool("axechop"), "axechop"),
            (HeldPose::Tool("shoveldig"), "shoveldig"),
            (HeldPose::Tool("breakhand"), "breakhand"),
            (HeldPose::Item, "breakhand"),
            (HeldPose::Empty, "breakhand"),
        ] {
            let inputs = AvatarInputs {
                main_held: held,
                swing: Some(0.4),
                ..standing()
            };
            assert_eq!(
                AvatarState::from(&inputs).actions[0],
                Some((clip, Some(0.4)))
            );
        }
    }

    /// Without a swing, gestures play, then tools are carried ready and other items held.
    #[test]
    fn gestures_and_held_items() {
        let place = AvatarInputs {
            gesture: Some((Gesture::Place, Hand::Main, 0.5)),
            ..standing()
        };
        assert_eq!(
            AvatarState::from(&place).actions[0],
            Some(("placeblock", Some(0.5)))
        );
        let open = AvatarInputs {
            gesture: Some((Gesture::Interact, Hand::Main, 0.2)),
            ..standing()
        };
        assert_eq!(
            AvatarState::from(&open).actions[0],
            Some(("interact", Some(0.2)))
        );
        let tool = AvatarInputs {
            main_held: HeldPose::Tool("axechop"),
            ..standing()
        };
        assert_eq!(
            AvatarState::from(&tool).actions[2],
            Some(("helditemready", None))
        );
        let block = AvatarInputs {
            main_held: HeldPose::Item,
            ..standing()
        };
        assert_eq!(
            AvatarState::from(&block).actions[2],
            Some(("holdblock", None))
        );
        assert_eq!(AvatarState::from(&standing()).actions, [None; 4]);
    }

    /// The off hand's carry sits under the main hand's actions, each in its own rank.
    #[test]
    fn offhand_carry_follows_main_actions() {
        let carrying = AvatarInputs {
            main_held: HeldPose::Tool("pickaxe"),
            off_held: HeldPose::Item,
            ..standing()
        };
        assert_eq!(
            AvatarState::from(&carrying).actions,
            [
                None,
                None,
                Some(("helditemready", None)),
                Some(("holdblock_l", None))
            ]
        );
        let swinging = AvatarInputs {
            swing: Some(0.3),
            ..carrying
        };
        assert_eq!(
            AvatarState::from(&swinging).actions[0],
            Some(("pickaxe", Some(0.3)))
        );
        let tool = AvatarInputs {
            off_held: HeldPose::Tool("axechop"),
            ..carrying
        };
        assert_eq!(
            AvatarState::from(&tool).actions[3],
            Some(("helditemready_l", None))
        );
    }

    /// A placement by the off hand reaches with the left arm.
    #[test]
    fn offhand_place_uses_the_left_arm() {
        let inputs = AvatarInputs {
            gesture: Some((Gesture::Place, Hand::Off, 0.3)),
            ..standing()
        };
        let actions = AvatarState::from(&inputs).actions;
        assert_eq!(actions[0], None);
        assert_eq!(actions[1], Some(("placeblock_l", Some(0.3))));
    }

    /// An arms override, such as knapping, takes both arms alone.
    #[test]
    fn arms_override_takes_both_arms() {
        let inputs = AvatarInputs {
            arms: Some(("knapstrike", Some(0.5))),
            swing: Some(0.2),
            main_held: HeldPose::Item,
            off_held: HeldPose::Item,
            ..standing()
        };
        assert_eq!(
            AvatarState::from(&inputs).actions,
            [Some(("knapstrike", Some(0.5))), None, None, None]
        );
    }
}
