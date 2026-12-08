//! Knapping: with flint in both hands, the player picks a recipe and chips a 10×10 flake held
//! before the eyes, cell by cell, down to the recipe's outline.
//!
//! The screen is a menu screen without slots, so the cursor, movement and Escape follow the
//! menu rules. Input only asks for a cell ([`KnapCell`]); [`KnapContext::update`] settles
//! cancelling, the blow in progress and finishing, in that order, through one exit.

mod hud;
mod input;
mod view;

use std::time::Duration;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use typed_builder::TypedBuilder;
use voxel_assets::{ItemIcons, Items, KnappingRecipes, Translations};
use voxel_inventory::{Container, Item, ItemStack, KnappingPattern};
use voxel_world::DroppedItem;

use crate::avatar::Hand;
use crate::menu::{InventoryMenu, MenuControls};
use crate::{
    GameSettings, HotbarSelection, Inventory, Look, PhysicsPos, Player,
    PlayerView,
};
use hud::{KnapChoice, KnapPicker};
pub(crate) use hud::{KnapProgress, KnappingHint, KnappingPanel};
pub use input::KnapHover;
pub use view::KnapCore;

/// The eye pitch knapping holds, which puts the flake low in the middle of the view.
pub(crate) const KNAP_PITCH: f32 = -0.35;

/// How long a blow takes, and when in it the flint lands (its middle).
const STRIKE: Duration = Duration::from_nanos(266_666_667);
const HIT: Duration = Duration::from_nanos(133_333_333);
/// How long the hand recoils from a cell the recipe keeps.
const BOUNCE: Duration = Duration::from_nanos(166_666_667);

/// Asks to start knapping with what both hands hold.
#[derive(Event)]
pub(crate) struct StartKnapping;

/// Asks to knock off cell `row * 10 + col` of the flake being knapped.
#[derive(Clone, Copy, Debug, Event)]
pub struct KnapCell(pub usize);

/// A blow has landed and removed this cell; the view may shed chips even if the session ends.
#[derive(Event)]
pub(crate) struct CellRemoved(usize);

/// Where knapping stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Resource)]
pub enum Knapping {
    /// Not knapping.
    #[default]
    Idle,
    /// The recipe list is open.
    Choosing(Session),
    /// The flake is held before the eyes and struck.
    Striking(Session, Work),
}

/// What a knapping session started from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Session {
    /// The main hand's hammer and the off hand's core.
    pub hands: (Item, Item),
    /// The view and eye pitch to return to.
    pub back: (PlayerView, f32),
}

/// The flake being struck.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub struct Work {
    /// The chosen recipe's index in [`KnappingRecipes`].
    pub recipe: usize,
    /// The cells knocked off, one bit per cell.
    #[builder(default)]
    pub removed: u128,
    /// The blow in progress and when it started.
    #[builder(default)]
    pub blow: Option<(Duration, Blow)>,
    /// When striking began; a click on that same frame chose the recipe and strikes nothing.
    pub since: Duration,
}

/// A blow in progress.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Blow {
    /// The flint swings down at this cell.
    Strike(usize),
    /// The flint has landed and swings back.
    Follow,
    /// The hand recoils from a kept cell.
    Bounce,
}

impl Knapping {
    /// Whether a session is open.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.session().is_some()
    }

    /// The open session.
    fn session(&self) -> Option<Session> {
        match *self {
            Self::Idle => None,
            Self::Choosing(session) | Self::Striking(session, _) => {
                Some(session)
            }
        }
    }

    /// The view and pitch a save should keep: those before knapping took over the eyes.
    #[must_use]
    pub fn view_to_save(&self) -> Option<(PlayerView, f32)> {
        self.session().map(|session| session.back)
    }

    /// Spends one worked core when settling a live session or a save that will resume idle.
    pub(crate) fn settle_core(
        &self,
        slots: &mut Container<{ Inventory::SLOTS }>,
    ) {
        if let Self::Striking(session, work) = self
            && work.removed != 0
            && slots
                .stack(Inventory::OFFHAND)
                .is_some_and(|stack| stack.item == session.hands.1)
        {
            slots.take_one(Inventory::OFFHAND);
        }
    }

    /// Starts a blow at `cell` of a flake shaped by `pattern`, unless one is under way, the
    /// cell is gone or striking only began this frame: a kept cell only makes the hand recoil.
    fn strike(&mut self, cell: usize, pattern: KnappingPattern, now: Duration) {
        let Self::Striking(_, work) = self else {
            return;
        };
        if work.blow.is_some() || now <= work.since || cell >= 100 {
            return;
        }
        if pattern.keeps(cell) {
            work.blow = Some((now, Blow::Bounce));
        } else if work.removed & (1 << cell) == 0 {
            work.blow = Some((now, Blow::Strike(cell)));
        }
    }

    /// Takes a pending knapping request: opens the recipes both hands allow.
    pub(crate) fn start(
        _: On<'_, '_, StartKnapping>,
        mut ctx: KnapContext<'_, '_>,
        items: Option<Res<'_, Items>>,
        icons: Option<Res<'_, ItemIcons>>,
        translations: Res<'_, Translations>,
        settings: Res<'_, GameSettings>,
    ) {
        let (Some(main), Some(off)) = ctx.hands() else {
            return;
        };
        if ctx.state.is_active() || ctx.menu.is_open() {
            return;
        }
        let Some(recipes) = ctx.recipes.as_deref() else {
            return;
        };
        let locale = settings.locale(&translations);
        let entries: Vec<_> = recipes
            .for_hands(main, off)
            .map(|(index, recipe)| {
                let item = recipe.result.item;
                let name = items
                    .as_deref()
                    .and_then(|items| items.0.get(item))
                    .map(|def| translations.item_name(locale, def))
                    .unwrap_or_default();
                let icon = icons.as_deref().and_then(|icons| icons.get(item));
                (index, icon.cloned(), name)
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        let Ok((look, _)) = ctx.players.single() else {
            return;
        };
        let back = (*ctx.view, look.pitch);
        let panel = KnappingPanel::spawn(&mut ctx.commands, &entries);
        ctx.menu.open_knapping(&mut ctx.controls, panel);
        *ctx.state = Self::Choosing(Session {
            hands: (main, off),
            back,
        });
        tracing::info!("knapping: choosing among {} recipes", entries.len());
    }

    /// A pressed recipe starts striking: the flake rises before the eyes in first person.
    pub(crate) fn choose(
        event: On<'_, '_, Activate>,
        choices: Query<'_, '_, &KnapChoice>,
        pickers: Query<'_, '_, (Entity, &ChildOf), With<KnapPicker>>,
        mut ctx: KnapContext<'_, '_>,
    ) {
        let Ok(&KnapChoice(recipe)) = choices.get(event.entity) else {
            return;
        };
        let Self::Choosing(session) = *ctx.state else {
            return;
        };
        let work = Work::builder()
            .recipe(recipe)
            .since(ctx.time.elapsed())
            .build();
        *ctx.state = Self::Striking(session, work);
        *ctx.view = PlayerView::First;
        if let Ok((mut look, _)) = ctx.players.single_mut() {
            look.pitch = KNAP_PITCH;
        }
        for (picker, parent) in &pickers {
            ctx.commands.entity(picker).despawn();
            KnappingPanel::progress(&mut ctx.commands, parent.parent());
        }
        tracing::info!("knapping: striking recipe {}", recipe);
    }

    /// Requests a blow at the asked cell.
    pub(crate) fn request(
        event: On<'_, '_, KnapCell>,
        mut state: ResMut<'_, Self>,
        recipes: Option<Res<'_, KnappingRecipes>>,
        time: Res<'_, Time<Virtual>>,
    ) {
        let Self::Striking(_, work) = *state else {
            return;
        };
        let Some(recipe) =
            recipes.as_deref().and_then(|r| r.0.get(work.recipe))
        else {
            return;
        };
        state.strike(event.0, recipe.pattern, time.elapsed());
    }

    /// The arms' knapping action at `now`: a blow and its phase, the recoil and its phase,
    /// or the flake held ready; nothing outside striking.
    #[must_use]
    pub fn pose(&self, now: Duration) -> Option<(&'static str, Option<f32>)> {
        let Self::Striking(_, work) = self else {
            return None;
        };
        let phase = |start: Duration, length: Duration| {
            Some(now.saturating_sub(start).div_duration_f32(length).min(1.))
        };
        Some(match work.blow {
            Some((start, Blow::Strike(_) | Blow::Follow)) => {
                ("knapstrike", phase(start, STRIKE))
            }
            Some((start, Blow::Bounce)) => ("knapbounce", phase(start, BOUNCE)),
            None => ("knapready", None),
        })
    }

    /// Hands the arms to knapping while striking: they play its action, and the off hand's
    /// item gives way to the flake.
    pub(crate) fn drive_arms(
        state: Res<'_, Self>,
        time: Res<'_, Time<Virtual>>,
        mut arms: ResMut<'_, crate::avatar::ArmsOverride>,
    ) {
        arms.set_if_neq(crate::avatar::ArmsOverride {
            action: state.pose(time.elapsed()),
            hide_off_hand: matches!(*state, Self::Striking(..)),
        });
    }

    /// Leaving the game ends any session.
    pub(crate) fn reset(mut state: ResMut<'_, Self>) {
        *state = Self::Idle;
    }
}

/// Everything a knapping session reads and changes.
#[derive(SystemParam)]
pub(crate) struct KnapContext<'w, 's> {
    state: ResMut<'w, Knapping>,
    menu: ResMut<'w, InventoryMenu>,
    controls: MenuControls<'w, 's>,
    recipes: Option<Res<'w, KnappingRecipes>>,
    inventory: ResMut<'w, Inventory>,
    selection: Res<'w, HotbarSelection>,
    view: ResMut<'w, PlayerView>,
    players:
        Query<'w, 's, (&'static mut Look, &'static PhysicsPos), With<Player>>,
    time: Res<'w, Time<Virtual>>,
    commands: Commands<'w, 's>,
}

impl KnapContext<'_, '_> {
    /// What the main and the off hand hold.
    fn hands(&self) -> (Option<Item>, Option<Item>) {
        (
            self.inventory.held(Hand::Main, &self.selection),
            self.inventory.held(Hand::Off, &self.selection),
        )
    }

    /// Settles the session each frame: a closed screen or changed hands cancel it first, then
    /// a landing blow knocks its cell off, then a flake with nothing left to remove finishes.
    pub(crate) fn update(mut ctx: KnapContext<'_, '_>) {
        let Some(session) = ctx.state.session() else {
            return;
        };
        let (main, off) = ctx.hands();
        if !ctx.menu.knapping()
            || (main, off) != (Some(session.hands.0), Some(session.hands.1))
        {
            ctx.exit(session, None);
            return;
        }
        let now = ctx.time.elapsed();
        let Knapping::Striking(_, work) = &mut *ctx.state else {
            return;
        };
        match work.blow {
            Some((start, Blow::Strike(cell)))
                if now.saturating_sub(start) >= HIT =>
            {
                work.removed |= 1 << cell;
                work.blow = Some((start, Blow::Follow));
                ctx.commands.trigger(CellRemoved(cell));
            }
            Some((start, Blow::Follow))
                if now.saturating_sub(start) >= STRIKE =>
            {
                work.blow = None;
            }
            Some((start, Blow::Bounce))
                if now.saturating_sub(start) >= BOUNCE =>
            {
                work.blow = None;
            }
            _ => {}
        }
        let (recipe, removed) = (work.recipe, work.removed);
        let Some(recipe) = ctx.recipes.as_deref().and_then(|r| r.0.get(recipe))
        else {
            return;
        };
        if recipe.pattern.remaining(removed) == 0 {
            let result = recipe.result;
            tracing::info!("knapping: finished {:?}", result.item);
            ctx.exit(session, Some(result));
        }
    }

    /// Ends the session: settles the worked flake if it is still in the off hand,
    /// hands over `result` (dropping what the bag cannot hold), and gives back the view.
    fn exit(&mut self, session: Session, result: Option<ItemStack>) {
        self.state.settle_core(&mut self.inventory.slots);
        if let Some(result) = result {
            let rest = self
                .inventory
                .slots
                .insert_within(Inventory::STORAGE, result);
            let feet = self.players.single().map(|(_, pos)| pos.curr);
            if let (Some(rest), Ok(feet)) = (result.with_count(rest), feet)
                && let Some(drop) =
                    DroppedItem::new(rest, feet + Vec3::Y * 0.5, Vec3::ZERO)
            {
                drop.spawn(&mut self.commands);
            }
        }
        *self.view = session.back.0;
        if let Ok((mut look, _)) = self.players.single_mut() {
            look.pitch = session.back.1;
        }
        *self.state = Knapping::Idle;
        if self.menu.knapping() {
            self.menu.close(&mut self.controls);
        }
        tracing::info!(
            "knapping: {}",
            if result.is_some() {
                "finished"
            } else {
                "cancelled"
            }
        );
    }
}
