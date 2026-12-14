//! How YSM picks animations: the main state from the entity's state, and hand animations by
//! item, then category, then a generic fallback.

use std::sync::Arc;

use typed_builder::TypedBuilder;

use crate::animation::{Animation, AnimationSet};

/// What a hand holds, for animation lookup.
#[derive(Clone, Debug, Default, PartialEq, TypedBuilder)]
pub struct HandInput {
    /// The held item's id, such as `horizon:stone_pickaxe`.
    #[builder(default)]
    pub item: Option<String>,
    /// The item's animation category, such as `pickaxe` or `shovel`.
    #[builder(default)]
    pub category: Option<String>,
    /// How far through a swing, from 0 to 1; `None` when not swinging.
    #[builder(default)]
    pub stroke: Option<f32>,
    /// Whether the hand is using its item.
    #[builder(default)]
    pub using: bool,
}

impl HandInput {
    /// The first animation of `set` named `<prefix>$<item>`, `<prefix>:<category>`, or
    /// `fallback`, in that order.
    fn lookup(
        &self,
        set: &AnimationSet,
        prefix: &str,
        fallback: Option<&str>,
    ) -> Option<Found> {
        let by_item = self.item.as_ref().map(|item| format!("{prefix}${item}"));
        let by_category = self
            .category
            .as_ref()
            .map(|category| format!("{prefix}:{category}"));
        [by_item.as_deref(), by_category.as_deref(), fallback]
            .into_iter()
            .flatten()
            .find_map(|name| set.get_key_value(name))
            .map(Found::from)
    }
}

/// A named animation a controller can be asked to play.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    /// Its name.
    name: String,
    /// The animation.
    animation: Arc<Animation>,
}

impl From<(&str, &Arc<Animation>)> for Found {
    /// Owns a name and animation found in a set.
    fn from((name, animation): (&str, &Arc<Animation>)) -> Self {
        Self {
            name: name.to_owned(),
            animation: Arc::clone(animation),
        }
    }
}

impl Found {
    /// The name and animation, as a controller request takes them.
    pub(super) fn parts(&self) -> (&str, &Arc<Animation>) {
        (&self.name, &self.animation)
    }
}

/// Which hand a set of controllers serves; it decides the animation names they look up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Side {
    /// The main (right) hand.
    Main,
    /// The off (left) hand.
    Off,
}

impl Side {
    /// This hand's entry of a per-hand pair (main, off).
    pub(super) fn of<T>(self, pair: &[T; 2]) -> &T {
        let [main, off] = pair;
        match self {
            Self::Main => main,
            Self::Off => off,
        }
    }

    /// The prefix of the hold animations.
    fn hold(self) -> &'static str {
        match self {
            Self::Main => "hold_mainhand",
            Self::Off => "hold_offhand",
        }
    }

    /// The prefix of the swing animations and the generic swing it falls back to.
    fn swing(self) -> (&'static str, &'static str) {
        match self {
            Self::Main => ("swing", "swing_hand"),
            Self::Off => ("swing_offhand", "swing_offhand"),
        }
    }

    /// The prefix of the use animations; only the main hand has a use controller.
    fn using(self) -> Option<&'static str> {
        (self == Self::Main).then_some("use_mainhand")
    }
}

/// A hand's hold, swing and use animations, looked up again only when what the hand holds
/// changes, so a frame does no name building or hashing.
#[derive(Clone, Debug, TypedBuilder)]
pub(super) struct HandAnimations {
    /// Which hand.
    side: Side,
    /// The item and category they were looked up for; `None` before the first lookup.
    #[builder(default)]
    key: Option<(Option<String>, Option<String>)>,
    /// The hold animation.
    #[builder(default)]
    pub hold: Option<Found>,
    /// The swing animation.
    #[builder(default)]
    pub swing: Option<Found>,
    /// The use animation.
    #[builder(default)]
    pub using: Option<Found>,
}

impl HandAnimations {
    /// Looks the animations up again in `set` if `hand` holds something new. An empty hand
    /// with no category holds with `<prefix>:empty`.
    pub(super) fn resolve(&mut self, set: &AnimationSet, hand: &HandInput) {
        let current = self.key.as_ref().is_some_and(|(item, category)| {
            *item == hand.item && *category == hand.category
        });
        if current {
            return;
        }
        let hold = self.side.hold();
        let bare = hand.item.is_none() && hand.category.is_none();
        let empty = format!("{hold}:empty");
        self.hold = hand.lookup(set, hold, bare.then_some(empty.as_str()));
        let (swing, fallback) = self.side.swing();
        self.swing = hand.lookup(set, swing, Some(fallback));
        self.using = self
            .side
            .using()
            .and_then(|prefix| hand.lookup(set, prefix, Some(prefix)));
        self.key = Some((hand.item.clone(), hand.category.clone()));
    }
}
