//! The title screen: the saved worlds, where one is played, created or deleted.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bevy::ecs::system::SystemParam;
use bevy::input::mouse::MouseScrollUnit;
use bevy::input_focus::AutoFocus;
use bevy::picking::events::PointerScroll;
use bevy::prelude::*;
use bevy::text::{EditableText, TextCursorStyle};
use bevy::ui_widgets::{Activate, Button as PressButton, TextInput};
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use voxel_assets::{Blocks, Translations};
use voxel_core::{GameState, WorldSeed};
use voxel_world::{Generator, Level, SaveError, SaveRoot, WorldSave};

use crate::settings::{GameSettings, LocalizedText, Skin};
use crate::theme::{GlassScreen, TEXT, TEXT_BRIGHT, TEXT_DIM, WARNING};
use crate::{
    CancelConnection, ConnectionStatus, HostRequest, JoinRequest,
    MultiplayerMenu, SaveDecision, UnsavedProgress,
};

mod forms;
mod layout;
mod loading;
mod worlds;

/// The page the title screen shows; every change rebuilds the screen, except choosing a
/// world, which only repaints the rows so the list keeps its scroll position.
#[derive(Resource)]
enum TitlePage {
    /// The saved worlds, latest first, with the chosen one and when it was chosen.
    Worlds {
        worlds: Vec<(PathBuf, Result<Level, SaveError>)>,
        chosen: usize,
        chosen_at: Duration,
        problem: Option<String>,
    },
    /// The form for a new world, holding what was typed when creating it failed.
    Create {
        name: String,
        seed: String,
        problem: Option<String>,
    },
    Join {
        addr: String,
        name: String,
        problem: Option<String>,
    },
    /// Asks before deleting the world in `dir`.
    Delete { dir: PathBuf, name: String },
}

impl TitlePage {
    /// The world list as it is on disk, with the latest world chosen.
    fn list(root: Option<&SaveRoot>, problem: Option<String>) -> Self {
        Self::Worlds {
            worlds: root.map(SaveRoot::worlds).unwrap_or_default(),
            chosen: 0,
            chosen_at: Duration::ZERO,
            problem,
        }
    }
}

/// What pressing a title screen button or world entry does.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
enum TitleAction {
    /// Chooses the world at this list index; choosing it again quickly plays it.
    Choose(usize),
    Multiplayer,
    Connect,
    Play,
    New,
    Delete,
    Quit,
    Create,
    Back,
    ConfirmDelete,
    /// Stop only the pending request, without removing the chosen world.
    Cancel,
    /// Only this action may release a failed integrated save.
    ResolveSave(SaveDecision),
}

/// A text field of the new world form.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
enum FormField {
    Name,
    Seed,
    Address,
}

/// Root of the title screen.
#[derive(Component)]
struct TitleScreen;

/// Tracks the last displayed second and stage so idle frames do not reflow text.
#[derive(Component)]
struct LoadingLabel {
    started: Duration,
    // Loading can progress from generation to remote delivery within the same second.
    last: Option<(&'static str, Option<u8>, u64)>,
}

/// Fill of the current generation stage, independent of the dialog actions.
#[derive(Component)]
struct LoadingBar;

/// The scrolling list of saved worlds.
#[derive(Component)]
struct WorldList;

/// Everything the title screen reads and changes.
#[derive(SystemParam, typed_builder::TypedBuilder)]
struct TitleMenu<'w, 's> {
    commands: Commands<'w, 's>,
    page: ResMut<'w, TitlePage>,
    #[builder(default)]
    net: Option<ResMut<'w, MultiplayerMenu>>,
    #[builder(default)]
    failure: Option<Res<'w, UnsavedProgress>>,
    #[builder(default)]
    root: Option<Res<'w, SaveRoot>>,
    blocks: Res<'w, Blocks>,
    generator: Res<'w, Generator>,
    settings: Res<'w, GameSettings>,
    translations: Res<'w, Translations>,
    #[builder(default)]
    seed: Option<Res<'w, WorldSeed>>,
    time: Res<'w, Time<Real>>,
    fields: Query<'w, 's, (&'static FormField, &'static EditableText)>,
    rows: Query<'w, 's, (&'static TitleAction, &'static mut Skin)>,
    screens: Query<'w, 's, Entity, With<TitleScreen>>,
    exit: MessageWriter<'w, AppExit>,
}

/// Spawns the pages of the title screen in the player's language.
struct TitleBuilder<'a, 'w, 's> {
    commands: &'a mut Commands<'w, 's>,
    translations: &'a Translations,
    locale: &'a str,
}

impl TitleMenu<'_, '_> {
    /// Two presses on the same world within this time play it.
    const DOUBLE_PRESS: Duration = Duration::from_millis(400);

    /// On entering the title screen: a camera for the menu, a free pointer, and the list of
    /// saved worlds. Apps without a folder of saved worlds show nothing.
    fn open(
        mut commands: Commands<'_, '_>,
        root: Option<Res<'_, SaveRoot>>,
        network: Option<Res<'_, MultiplayerMenu>>,
        assets: Option<Res<'_, AssetServer>>,
        images: Option<Res<'_, Assets<Image>>>,
        mut cursor: Query<'_, '_, &mut CursorOptions, With<PrimaryWindow>>,
    ) {
        // A remote-only client can rejoin from the title even without a save directory.
        if root.is_none() && network.is_none() {
            return;
        }
        commands.spawn((
            Name::new("Title camera"),
            Camera2d,
            Camera {
                clear_color: ClearColorConfig::Custom(Color::srgb(
                    0.058, 0.094, 0.130,
                )),
                ..default()
            },
            DespawnOnExit(GameState::Title),
        ));
        // Keep the panorama behind every page without reloading it during navigation.
        if let Some(assets) = assets
            && images.is_some()
        {
            commands.spawn((
                ImageNode::new(assets.load("ui/highlands.png")),
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100),
                    height: percent(100),
                    ..default()
                },
                GlobalZIndex(-100),
                Pickable::IGNORE,
                DespawnOnExit(GameState::Title),
            ));
        }
        // A world left from its settings screen hands back a captured pointer.
        if let Ok(mut cursor) = cursor.single_mut() {
            cursor.grab_mode = CursorGrabMode::None;
            cursor.visible = true;
        }
        let page = TitlePage::list(root.as_deref(), None);
        if let TitlePage::Worlds { worlds, .. } = &page
            && let Some(root) = root
        {
            tracing::info!(
                "title screen: {} worlds in {}",
                worlds.len(),
                root.0.display()
            );
        }
        commands.insert_resource(page);
    }

    /// Replaces the shown page with the current one.
    fn show(
        mut menu: TitleMenu<'_, '_>,
        status: Option<Res<'_, ConnectionStatus>>,
        mut loading: Local<'_, bool>,
    ) {
        // Only rebuild when switching views. Updating the meter must retain focus and buttons.
        // A failed save replaces the whole page. Never offer deletion or a second
        // launch while the suspended simulation still owns the world.
        let overlay = status.is_some() || menu.failure.is_some();
        if !menu.page.is_changed()
            && *loading == overlay
            && !menu
                .failure
                .as_ref()
                .is_some_and(|failure| failure.is_changed())
        {
            return;
        }
        *loading = overlay;
        for screen in &menu.screens {
            menu.commands.entity(screen).despawn();
        }
        let mut builder = TitleBuilder {
            commands: &mut menu.commands,
            translations: &menu.translations,
            locale: menu.settings.locale(&menu.translations),
        };
        if let Some(failure) = &menu.failure {
            builder.save_failure(failure);
            return;
        }
        // Keep the underlying page for failed or cancelled joins. Only the
        // loading panel can receive input while the server owns the save.
        if let Some(status) = status {
            builder.loading(&status, menu.time.elapsed());
            return;
        }
        match &*menu.page {
            TitlePage::Worlds {
                worlds,
                chosen,
                problem,
                ..
            } => builder.worlds(
                worlds,
                *chosen,
                problem.as_deref(),
                menu.net.is_some(),
                menu.root.is_some(),
            ),
            TitlePage::Create {
                name,
                seed,
                problem,
            } => builder.create(name, seed, problem.as_deref()),
            TitlePage::Delete { name, .. } => builder.delete(name),
            TitlePage::Join {
                addr,
                name,
                problem,
            } => builder.join(addr, name, problem.as_deref()),
        }
    }

    /// Applies a press on a title screen button or world entry.
    fn press(
        event: On<'_, '_, Activate>,
        actions: Query<'_, '_, &TitleAction>,
        // Settings buttons press too, while no title page exists.
        If(mut menu): If<TitleMenu<'_, '_>>,
    ) {
        let Ok(&action) = actions.get(event.entity) else {
            return;
        };
        // Reject stale presses from either side of a modal transition.
        if menu.failure.is_some()
            != matches!(action, TitleAction::ResolveSave(_))
        {
            return;
        }
        // Ignore duplicate activation of stale rows, but always let the
        // player cancel a long generation or quit from the loading panel.
        if menu.net.as_ref().is_some_and(|net| net.connecting)
            && !matches!(action, TitleAction::Cancel | TitleAction::Quit)
        {
            return;
        }
        tracing::info!("title screen: {:?}", action);
        match action {
            TitleAction::Multiplayer => {
                let name = menu
                    .net
                    .as_ref()
                    .map(|net| net.name.clone())
                    .unwrap_or_default();
                *menu.page = TitlePage::Join {
                    addr: "127.0.0.1:25565".into(),
                    name,
                    problem: None,
                };
            },
            TitleAction::Connect => menu.connect(),
            TitleAction::Choose(index) => menu.choose(index),
            TitleAction::Play => menu.play(),
            TitleAction::New => {
                let name = menu.text("title.default_name").to_owned();
                let seed = menu
                    .seed
                    .as_ref()
                    .map(|seed| seed.0.to_string())
                    .unwrap_or_default();
                *menu.page = TitlePage::Create {
                    name,
                    seed,
                    problem: None,
                };
            },
            TitleAction::Delete => menu.ask_delete(),
            TitleAction::ConfirmDelete => menu.delete(),
            TitleAction::Create => menu.create(),
            TitleAction::Back => {
                *menu.page = TitlePage::list(menu.root.as_deref(), None)
            },
            TitleAction::Cancel => menu.cancel(),
            TitleAction::ResolveSave(decision) => {
                menu.commands.insert_resource(decision);
            },
            TitleAction::Quit => {
                menu.exit.write(AppExit::Success);
            },
        }
    }

    /// Return to the join form or refresh the world list, including a newly created save.
    fn cancel(&mut self) {
        self.commands.init_resource::<CancelConnection>();
        // Keep a previously selected save or join form intact. Only creation
        // changed the set of worlds while the loading panel was visible.
        if matches!(*self.page, TitlePage::Create { .. }) {
            *self.page = TitlePage::list(self.root.as_deref(), None);
        }
    }

    /// Give keyboard users the same cancellation path as the loading button.
    fn escape(
        mut menu: TitleMenu<'_, '_>,
        keys: Option<Res<'_, ButtonInput<KeyCode>>>,
    ) {
        if keys.is_some_and(|input| input.just_pressed(KeyCode::Escape)) {
            menu.cancel();
        }
    }

    /// The translation of `key` in the player's language.
    fn text(&self, key: &'static str) -> &str {
        self.translations
            .text(self.settings.locale(&self.translations), key)
    }

    /// Chooses the world at `index`; choosing the chosen world again at once plays it.
    fn choose(&mut self, index: usize) {
        let now = self.time.elapsed();
        // A rebuilt list would scroll back to the top, away from the chosen row.
        let TitlePage::Worlds {
            chosen, chosen_at, ..
        } = self.page.bypass_change_detection()
        else {
            return;
        };
        if *chosen == index
            && now.saturating_sub(*chosen_at) < Self::DOUBLE_PRESS
        {
            self.play();
            return;
        }
        (*chosen, *chosen_at) = (index, now);
        for (action, mut skin) in &mut self.rows {
            if let TitleAction::Choose(row) = *action {
                skin.set_if_neq(Skin::Entry(row == index));
            }
        }
    }

    /// Plays the chosen world, or shows why it cannot be opened.
    fn play(&mut self) {
        let TitlePage::Worlds { worlds, chosen, .. } = &*self.page else {
            return;
        };
        let Some((dir, _)) = worlds.get(*chosen) else {
            return;
        };
        let dir = dir.clone();
        let entered = WorldSave::open(dir.clone(), Arc::clone(&self.blocks.0))
            .and_then(|save| self.enter(save));
        if let Err(error) = entered {
            tracing::error!("cannot play world {}: {}", dir.display(), error);
            *self.page =
                TitlePage::list(self.root.as_deref(), Some(error.to_string()));
        }
    }

    /// Asks before deleting the chosen world.
    fn ask_delete(&mut self) {
        let TitlePage::Worlds { worlds, chosen, .. } = &*self.page else {
            return;
        };
        let Some((dir, level)) = worlds.get(*chosen) else {
            return;
        };
        let name = level.as_ref().map_or_else(
            |_error| {
                dir.file_name().unwrap_or_default().to_string_lossy().into()
            },
            |level| level.name.clone(),
        );
        *self.page = TitlePage::Delete {
            dir: dir.clone(),
            name,
        };
    }

    /// Deletes the world the page asked about and lists the rest.
    fn delete(&mut self) {
        let TitlePage::Delete { dir, .. } = &*self.page else {
            return;
        };
        let Some(root) = self.root.as_deref() else {
            return;
        };
        let problem = root.delete(dir).err().map(|error| {
            tracing::error!("cannot delete world {}: {}", dir.display(), error);
            error.to_string()
        });
        *self.page = TitlePage::list(self.root.as_deref(), problem);
    }

    /// Hands the selected save to the installed network client or enters a standalone world.
    fn enter(&mut self, save: WorldSave) -> Result<(), SaveError> {
        if let Some(net) = self.net.as_mut() {
            net.connecting = true;
            self.commands.insert_resource(HostRequest(save));
            Ok(())
        } else {
            save.enter(&mut self.commands, &self.generator)
        }
    }

    /// Validates the join form and leaves transport establishment to the game plugin.
    fn connect(&mut self) {
        let Some(net) = self.net.as_mut() else {
            return;
        };
        let mut name = String::new();
        let mut addr = String::new();
        for (field, text) in &self.fields {
            match field {
                FormField::Address => addr = text.value().to_string(),
                FormField::Name => name = text.value().to_string(),
                FormField::Seed => {},
            }
        }
        let problem = match addr.trim().parse() {
            Ok(endpoint) => {
                net.name = name.trim().to_owned();
                net.connecting = true;
                self.commands.insert_resource(JoinRequest(endpoint));
                None
            },
            Err(error) => Some(format!("{error}")),
        };
        *self.page = TitlePage::Join {
            addr,
            name,
            problem,
        };
    }

    /// Delivers asynchronous failures after returning from a session or a refused handshake.
    fn notice(mut menu: TitleMenu<'_, '_>) {
        if let Some(reason) =
            menu.net.as_mut().and_then(|net| net.notice.take())
        {
            match &mut *menu.page {
                TitlePage::Join { problem, .. } => *problem = Some(reason),
                page => {
                    *page = TitlePage::list(menu.root.as_deref(), Some(reason))
                },
            }
        }
    }

    /// Creates a world from the form and plays it, or shows why it could not be created.
    fn create(&mut self) {
        let (mut name, mut seed) = (String::new(), String::new());
        for (field, text) in &self.fields {
            let value = text.value().to_string();
            match field {
                FormField::Name => name = value,
                FormField::Seed => seed = value,
                FormField::Address => {},
            }
        }
        let shown = match name.trim() {
            "" => self.text("title.default_name").to_owned(),
            trimmed => trimmed.to_owned(),
        };
        let level = Level::builder()
            .name(shown.clone())
            .seed(Level::parse_seed(&seed))
            .build();
        let Some(root) = self.root.as_deref() else {
            return;
        };
        let dir = root.new_folder(&shown);
        let created =
            WorldSave::create(dir.clone(), &level, Arc::clone(&self.blocks.0))
                .and_then(|save| self.enter(save));
        if let Err(error) = created {
            tracing::error!(
                "cannot create world in {}: {}",
                dir.display(),
                error
            );
            *self.page = TitlePage::Create {
                name,
                seed,
                problem: Some(error.to_string()),
            };
        }
    }
}

/// Build the title before the same frame's shared skin and localization pass.
#[derive(SystemSet, Clone, Debug, Hash, PartialEq, Eq)]
pub struct TitleContent;

/// The title screen, shown once content has loaded when [`voxel_core::AfterLoading`]
/// names it; the game inserts [`SaveRoot`] with it.
pub struct TitlePlugin;

impl Plugin for TitlePlugin {
    /// Handles title actions and updates the screen as its page changes.
    fn build(&self, app: &mut App) {
        app.add_observer(TitleMenu::press)
            .add_systems(
                OnEnter(GameState::Title),
                TitleMenu::open.run_if(resource_exists::<Generator>),
            )
            .add_systems(
                PreUpdate,
                TitleMenu::escape
                    .after(bevy::input::InputSystems)
                    .run_if(in_state(GameState::Title))
                    .run_if(resource_exists::<TitlePage>)
                    .run_if(resource_exists::<ConnectionStatus>),
            )
            // After transport dispatch but before Bevy builds the UI stack and paints
            // the controls. The replacement view must be complete in its first frame.
            .add_systems(
                Update,
                (
                    TitleMenu::notice,
                    TitleMenu::show,
                    LoadingLabel::refresh.run_if(resource_exists::<ConnectionStatus>),
                )
                    .chain()
                    .in_set(TitleContent)
                    .run_if(in_state(GameState::Title))
                    .run_if(resource_exists::<TitlePage>),
            );
    }
}
