//! Knapping: with flint in both hands, the player picks a recipe and chips a 10×10 flake held
//! before the eyes, cell by cell, down to the recipe's outline.
//!
//! The screen is a menu screen without slots, so the cursor, movement and Escape follow the
//! menu rules. Input only asks for a cell, clicked or swept over with the button held
//! ([`KnapCell`]); [`KnapContext::update`] settles cancelling, the blow in
//! progress and finishing, in that order, through one exit. A flake is finished once no
//! waste left on it touches the kept shape along an edge.

mod hud;
mod input;
mod view;

use std::time::Duration;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use typed_builder::TypedBuilder;
use voxel_assets::{ItemIcons, Items, KnappingRecipes, Translations};
use voxel_inventory::{
    Container, Item, ItemStack, KnappingPattern, KnappingRecipe,
};
use voxel_state::GameState;
use voxel_ui::GameSettings;
use voxel_world::DroppedItem;

use crate::hand::{ArmsOverride, KnapArms, OffHandTaken};
use crate::menu::{InventoryMenu, MenuControls};
use crate::{
    HotbarSelection, Inventory, LocalPlayer, Look, PhysicsPos, PlayerSet,
    PlayerView,
};
use hud::{KnapChoice, KnapPicker, KnapProgress, KnappingHint, KnappingPanel};
pub use input::KnapHover;
pub use view::KnapCore;

/// The eye pitch knapping holds, which puts the flake low in the middle of the view.
pub(crate) const KNAP_PITCH: f32 = -0.35;

/// `count` frames of the avatar's 30 fps clips.
const fn frames(count: u64) -> Duration {
    Duration::from_nanos(count * 1_000_000_000 / 30)
}

/// How long a blow takes: the `knapstrike` clip's eight frames.
pub(crate) const STRIKE: Duration = frames(8);
/// When in a blow the flint lands: the clip's fourth frame.
const HIT: Duration = frames(4);
/// How long the hand recoils from a cell the recipe keeps: the `knapbounce` clip's five frames.
pub(crate) const BOUNCE: Duration = frames(5);

/// Knapping's state, screen, flake and hold on the arms.
pub(crate) struct KnappingPlugin;

impl Plugin for KnappingPlugin {
    /// Registers the session, its observers and its per-frame systems; the systems that only
    /// matter while striking are skipped the rest of the time.
    fn build(&self, app: &mut App) {
        let in_game = in_state(GameState::InGame);
        app.init_resource::<KnapHover>()
            .add_message::<RemoteKnappingAction>()
            .add_observer(Knapping::mirror)
            .add_observer(Knapping::start)
            .add_observer(Knapping::choose)
            .add_observer(Knapping::request)
            .add_observer(KnapCore::shed_chips)
            .add_systems(OnEnter(GameState::InGame), KnappingHint::spawn)
            .add_systems(
                Update,
                (
                    KnapContext::update
                        .run_if(Knapping::active)
                        .run_if(in_game.clone()),
                    Knapping::drive_arms,
                    KnapCore::pick.run_if(in_game.clone()),
                )
                    .chain()
                    .after(InventoryMenu::return_loose)
                    .after(PlayerSet::Camera)
                    .before(PlayerSet::Interact),
            )
            .add_systems(
                Update,
                (
                    // Despawning a flake left over from a session also needs this to run.
                    KnapCore::follow
                        .run_if(
                            Knapping::striking
                                .or_eager(any_with_component::<KnapCore>),
                        )
                        .run_if(resource_exists::<Assets<StandardMaterial>>)
                        .run_if(resource_exists::<Assets<Mesh>>),
                    KnappingHint::follow,
                    KnapProgress::refresh.run_if(Knapping::striking),
                    KnapCore::highlight
                        .run_if(Knapping::striking)
                        .run_if(resource_exists::<
                            bevy::gizmos::config::GizmoConfigStore,
                        >),
                )
                    .after(KnapContext::update)
                    .run_if(in_game),
            );
    }
}

/// Reliable player intents for a remotely owned flake.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteKnappingAction {
    Start,
    Choose(u16),
    Strike([u8; 2]),
    Cancel,
}

/// Server-confirmed flake presentation, independent of its transport encoding.
#[derive(Event)]
pub enum RemoteKnappingScreen {
    Close,
    Choosing(Item),
    Striking {
        material: Item,
        recipe: u16,
        removed: u128,
    },
}

/// Assets used to label the available recipes when the picker opens.
#[derive(SystemParam, TypedBuilder)]
struct PickerAssets<'w> {
    #[builder(default)]
    items: Option<Res<'w, Items>>,
    #[builder(default)]
    icons: Option<Res<'w, ItemIcons>>,
    translations: Res<'w, Translations>,
    settings: Res<'w, GameSettings>,
}

/// Asks to start knapping with what both hands hold.
#[derive(Event)]
pub(crate) struct StartKnapping;

/// Asks to knock off cell `row * KnappingPattern::SIZE + col` of the flake being knapped.
#[derive(Clone, Copy, Debug, Event)]
pub enum KnapCell {
    /// Clicked: a blow, or a recoil from a kept cell.
    Click(usize),
    /// Swept over with the button held: a blow, or a fall while the hand is busy.
    Sweep(usize),
}

/// A blow has landed and removed this cell; the view may shed chips even if the session ends.
#[derive(Event)]
pub(crate) struct CellRemoved(usize);

/// Where knapping stands.
#[derive(Clone, Copy, Component, Debug, Default, PartialEq)]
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
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub struct Session {
    /// The main hand's hammerstone.
    pub hammer: Item,
    /// The off hand's core, worked into the flake.
    pub core: Item,
    /// The view to return to.
    pub view: PlayerView,
    /// The eye pitch to return to.
    pub pitch: f32,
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

impl Work {
    /// Whether `cell` has been knocked off.
    #[must_use]
    pub fn is_removed(&self, cell: usize) -> bool {
        self.removed & (1 << cell) != 0
    }

    /// Starts a blow at `cell` of a flake shaped by `pattern`, unless one is under way, the
    /// cell is gone or striking only began this frame: a kept cell only makes the hand recoil.
    fn strike(&mut self, cell: usize, pattern: KnappingPattern, now: Duration) {
        if self.blow.is_some()
            || now <= self.since
            || cell >= KnappingPattern::SIZE * KnappingPattern::SIZE
        {
            return;
        }
        if pattern.keeps(cell) {
            self.blow = Some((now, Blow::Bounce));
        } else if !self.is_removed(cell) {
            self.blow = Some((now, Blow::Strike(cell)));
        }
    }

    /// Knocks `cell` off as the held button sweeps over it: a free hand strikes it, and a
    /// busy one lets it fall at once without a blow of its own, so a quick sweep need not
    /// wait for the swing. Kept and fallen cells are passed over. Returns a cell that fell.
    fn sweep(
        &mut self,
        cell: usize,
        pattern: KnappingPattern,
        now: Duration,
    ) -> Option<usize> {
        if now <= self.since
            || cell >= KnappingPattern::SIZE * KnappingPattern::SIZE
            || pattern.keeps(cell)
            || self.is_removed(cell)
        {
            return None;
        }
        match self.blow {
            None => {
                self.blow = Some((now, Blow::Strike(cell)));
                None
            },
            Some((_, Blow::Strike(aimed))) if aimed == cell => None,
            Some(_) => {
                self.removed |= 1 << cell;
                Some(cell)
            },
        }
    }

    /// Moves the blow in progress on to `now`: a strike that lands knocks its cell off and
    /// returns it, and a finished swing or recoil frees the hand.
    fn advance(&mut self, now: Duration) -> Option<usize> {
        let (start, blow) = self.blow?;
        let elapsed = now.saturating_sub(start);
        match blow {
            Blow::Strike(cell) if elapsed >= HIT => {
                self.removed |= 1 << cell;
                self.blow = Some((start, Blow::Follow));
                return Some(cell);
            },
            Blow::Follow if elapsed >= STRIKE => self.blow = None,
            Blow::Bounce if elapsed >= BOUNCE => self.blow = None,
            _ => {},
        }
        None
    }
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
            },
        }
    }

    /// Run condition: whether the local player has an open knapping session.
    fn active(player: Query<'_, '_, &Self, With<LocalPlayer>>) -> bool {
        player.single().is_ok_and(Self::is_active)
    }

    /// Run condition: whether the local player is striking a flake.
    fn striking(player: Query<'_, '_, &Self, With<LocalPlayer>>) -> bool {
        matches!(player.single(), Ok(Self::Striking(..)))
    }

    /// While striking, the session, the flake and its recipe among `recipes`.
    fn work<'a>(
        &self,
        recipes: Option<&'a KnappingRecipes>,
    ) -> Option<(Session, Work, &'a KnappingRecipe)> {
        let Self::Striking(session, work) = *self else {
            return None;
        };
        Some((session, work, recipes?.0.get(work.recipe)?))
    }

    /// The view and pitch a save should keep: those before knapping took over the eyes.
    #[must_use]
    pub fn view_to_save(&self) -> Option<(PlayerView, f32)> {
        self.session().map(|session| (session.view, session.pitch))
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
                .is_some_and(|stack| stack.item == session.core)
        {
            slots.take_one(Inventory::OFFHAND);
        }
    }

    /// Takes a pending knapping request: opens the recipes both hands allow.
    fn start(
        _: On<'_, '_, StartKnapping>,
        mut ctx: KnapContext<'_, '_>,
        assets: PickerAssets<'_>,
    ) {
        let (Some(main), Some(off)) = ctx.inventory.hands(&ctx.selection)
        else {
            return;
        };
        if ctx.state.is_active() || ctx.menu.is_open() {
            return;
        }
        if ctx.remote.is_some() {
            ctx.commands.write_message(RemoteKnappingAction::Start);
            return;
        }
        ctx.open_picker(main, off, &assets);
    }

    /// Applies confirmed state transitions without spending items on the client.
    fn mirror(
        event: On<'_, '_, RemoteKnappingScreen>,
        mut ctx: KnapContext<'_, '_>,
        assets: PickerAssets<'_>,
        pickers: Query<'_, '_, (Entity, &ChildOf), With<KnapPicker>>,
    ) {
        match *event {
            RemoteKnappingScreen::Close => {
                if let Some(session) = ctx.state.session() {
                    ctx.restore(session);
                }
            },
            RemoteKnappingScreen::Choosing(item) => {
                if !ctx.state.is_active() {
                    if ctx.menu.is_open() {
                        ctx.commands
                            .write_message(RemoteKnappingAction::Cancel);
                    } else {
                        ctx.open_picker(item, item, &assets);
                    }
                }
            },
            RemoteKnappingScreen::Striking {
                material,
                recipe,
                removed,
            } => {
                if let Self::Choosing(session) = **ctx.state
                    && session.core == material
                    && ctx.menu.knapping()
                {
                    ctx.begin_work(session, usize::from(recipe), &pickers);
                }
                if let Self::Striking(_, work) = &mut **ctx.state
                    && work.recipe == usize::from(recipe)
                {
                    work.removed = removed;
                }
            },
        }
    }

    /// A pressed recipe starts striking: the flake rises before the eyes in first person.
    fn choose(
        event: On<'_, '_, Activate>,
        choices: Query<'_, '_, &KnapChoice>,
        pickers: Query<'_, '_, (Entity, &ChildOf), With<KnapPicker>>,
        mut ctx: KnapContext<'_, '_>,
    ) {
        let Ok(&KnapChoice(recipe)) = choices.get(event.entity) else {
            return;
        };
        let Self::Choosing(session) = **ctx.state else {
            return;
        };
        if ctx.remote.is_some() {
            if let Ok(index) = u16::try_from(recipe) {
                ctx.commands
                    .write_message(RemoteKnappingAction::Choose(index));
            }
            return;
        }
        ctx.begin_work(session, recipe, &pickers);
    }

    /// Answers the asked cell: a click with a blow, a sweep with a blow or a cell that falls
    /// at once, shedding its chips.
    fn request(
        event: On<'_, '_, KnapCell>,
        mut state: Single<'_, '_, &mut Self, With<LocalPlayer>>,
        recipes: Option<Res<'_, KnappingRecipes>>,
        remote: Option<Res<'_, voxel_world::RemoteWorld>>,
        time: Res<'_, Time<Virtual>>,
        mut commands: Commands<'_, '_>,
    ) {
        let Some((session, mut work, recipe)) = state.work(recipes.as_deref())
        else {
            return;
        };
        if remote.is_some() {
            let (KnapCell::Click(cell) | KnapCell::Sweep(cell)) = *event;
            if time.elapsed() > work.since
                && cell < KnappingPattern::SIZE.pow(2)
                && !work.is_removed(cell)
            {
                commands.write_message(RemoteKnappingAction::Strike([
                    (cell % KnappingPattern::SIZE) as u8,
                    (cell / KnappingPattern::SIZE) as u8,
                ]));
            }
            return;
        }
        let now = time.elapsed();
        let fell = match *event {
            KnapCell::Click(cell) => {
                work.strike(cell, recipe.pattern, now);
                None
            },
            KnapCell::Sweep(cell) => work.sweep(cell, recipe.pattern, now),
        };
        if let Some(cell) = fell {
            commands.trigger(CellRemoved(cell));
        }
        state.set_if_neq(Self::Striking(session, work));
    }

    /// The arms' knapping action at `now`: a blow (strike or recoil) and its phase, or the
    /// flake held ready; nothing outside striking.
    fn pose(&self, now: Duration) -> Option<KnapArms> {
        let Self::Striking(_, work) = self else {
            return None;
        };
        let phase = |start: Duration, length: Duration| {
            now.saturating_sub(start).div_duration_f32(length).min(1.)
        };
        Some(match work.blow {
            Some((start, Blow::Strike(_) | Blow::Follow)) => KnapArms::Blow {
                phase: phase(start, STRIKE),
            },
            Some((start, Blow::Bounce)) => KnapArms::Blow {
                phase: phase(start, BOUNCE),
            },
            None => KnapArms::Ready,
        })
    }

    /// Hands the arms to knapping while striking: they play its action, and the off hand's
    /// item gives way to the flake. The action's phase changes every frame of a blow; the
    /// off hand changes only when striking starts or ends.
    fn drive_arms(
        state: Single<'_, '_, &Self, With<LocalPlayer>>,
        time: Res<'_, Time<Virtual>>,
        mut arms: Single<'_, '_, &mut ArmsOverride, With<LocalPlayer>>,
        mut taken: Single<'_, '_, &mut OffHandTaken, With<LocalPlayer>>,
    ) {
        arms.set_if_neq(ArmsOverride(state.pose(time.elapsed())));
        taken.set_if_neq(OffHandTaken(matches!(*state, Self::Striking(..))));
    }
}

/// Everything a knapping session reads and changes.
#[derive(SystemParam, TypedBuilder)]
struct KnapContext<'w, 's> {
    state: Single<'w, 's, &'static mut Knapping, With<LocalPlayer>>,
    menu: ResMut<'w, InventoryMenu>,
    controls: MenuControls<'w, 's>,
    #[builder(default)]
    remote: Option<Res<'w, voxel_world::RemoteWorld>>,
    #[builder(default)]
    recipes: Option<Res<'w, KnappingRecipes>>,
    inventory: Single<'w, 's, &'static mut Inventory, With<LocalPlayer>>,
    selection: Single<'w, 's, &'static HotbarSelection, With<LocalPlayer>>,
    view: ResMut<'w, PlayerView>,
    players: Query<
        'w,
        's,
        (&'static mut Look, &'static PhysicsPos),
        With<LocalPlayer>,
    >,
    time: Res<'w, Time<Virtual>>,
    commands: Commands<'w, 's>,
}

impl KnapContext<'_, '_> {
    /// Opens the same recipe picker for a local or server-confirmed pair of stones.
    fn open_picker(
        &mut self,
        main: Item,
        off: Item,
        assets: &PickerAssets<'_>,
    ) {
        let Some(recipes) = self.recipes.as_deref() else {
            return;
        };
        let locale = assets.settings.locale(&assets.translations);
        let entries: Vec<_> = recipes
            .for_hands(main, off)
            .map(|(index, recipe)| {
                let item = recipe.result.item;
                let name = assets
                    .items
                    .as_deref()
                    .and_then(|items| {
                        assets.translations.name_of(locale, items, item)
                    })
                    .unwrap_or_default();
                let icon =
                    assets.icons.as_deref().and_then(|icons| icons.get(item));
                (index, icon.cloned(), name)
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        let Ok((look, _)) = self.players.single() else {
            return;
        };
        let session = Session::builder()
            .hammer(main)
            .core(off)
            .view(*self.view)
            .pitch(look.pitch)
            .build();
        let panel = KnappingPanel::spawn(&mut self.commands, &entries);
        self.menu.open_knapping(&mut self.controls, panel);
        **self.state = Knapping::Choosing(session);
        tracing::info!("knapping: choosing among {} recipes", entries.len());
    }

    /// Switches the recipe picker to its progress display and positions the flake.
    fn begin_work(
        &mut self,
        session: Session,
        recipe: usize,
        pickers: &Query<'_, '_, (Entity, &ChildOf), With<KnapPicker>>,
    ) {
        let work = Work::builder()
            .recipe(recipe)
            .since(self.time.elapsed())
            .build();
        **self.state = Knapping::Striking(session, work);
        *self.view = PlayerView::First;
        if let Ok((mut look, _)) = self.players.single_mut() {
            look.pitch = KNAP_PITCH;
        }
        for (picker, parent) in pickers {
            self.commands.entity(picker).despawn();
            KnappingPanel::progress(&mut self.commands, parent.parent());
        }
        tracing::info!("knapping: striking recipe {}", recipe);
    }

    /// Settles the session each frame: a closed screen or changed hands cancel it first, then
    /// a landing blow knocks its cell off, then a flake whose kept shape is cut free finishes
    /// (the waste still on it goes with the flake). The state is written only when the flake
    /// or its blow changes.
    fn update(mut ctx: KnapContext<'_, '_>) {
        let Some(session) = ctx.state.session() else {
            return;
        };
        // Remote inventory already excludes the reserved core; only sync can finish it.
        if ctx.remote.is_some() {
            return;
        }
        if !ctx.menu.knapping()
            || ctx.inventory.hands(&ctx.selection)
                != (Some(session.hammer), Some(session.core))
        {
            ctx.exit(session, None);
            return;
        }
        let Some((_, mut work, recipe)) =
            ctx.state.work(ctx.recipes.as_deref())
        else {
            return;
        };
        if let Some(cell) = work.advance(ctx.time.elapsed()) {
            ctx.commands.trigger(CellRemoved(cell));
        }
        let finished = recipe
            .pattern
            .is_cut_free(work.removed)
            .then_some(recipe.result);
        ctx.state.set_if_neq(Knapping::Striking(session, work));
        if let Some(result) = finished {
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
        self.restore(session);
        tracing::info!(
            "knapping: {}",
            if result.is_some() {
                "finished"
            } else {
                "cancelled"
            }
        );
    }

    /// Restores camera and cursor ownership after either authority closes the screen.
    fn restore(&mut self, session: Session) {
        *self.view = session.view;
        if let Ok((mut look, _)) = self.players.single_mut() {
            look.pitch = session.pitch;
        }
        **self.state = Knapping::Idle;
        if self.menu.knapping() {
            self.menu.dismiss(&mut self.controls);
        }
    }
}
