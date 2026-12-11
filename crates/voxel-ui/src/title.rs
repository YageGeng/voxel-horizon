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
use voxel_state::{GameState, WorldSeed};
use voxel_world::{Generator, Level, SaveError, SaveRoot, WorldSave};

use crate::settings::{GameSettings, LocalizedText, Skin};
use crate::theme::{GlassScreen, TEXT, TEXT_BRIGHT, TEXT_DIM, WARNING};
use crate::{HostRequest, JoinRequest, MultiplayerMenu};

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
                    0.76, 0.80, 0.84,
                )),
                ..default()
            },
            DespawnOnExit(GameState::Title),
        ));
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
    fn show(mut menu: TitleMenu<'_, '_>) {
        for screen in &menu.screens {
            menu.commands.entity(screen).despawn();
        }
        let mut builder = TitleBuilder {
            commands: &mut menu.commands,
            translations: &menu.translations,
            locale: menu.settings.locale(&menu.translations),
        };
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
        tracing::info!("title screen: {:?}", action);
        // Keep the selected session stable until the handshake finishes.
        if menu.net.as_ref().is_some_and(|net| net.connecting) {
            return;
        }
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
            TitleAction::Quit => {
                menu.exit.write(AppExit::Success);
            },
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

impl WorldList {
    /// Scrolls the list under the mouse wheel.
    fn scroll(
        mut event: On<'_, '_, PointerScroll>,
        mut lists: Query<
            '_,
            '_,
            (&mut ScrollPosition, &ComputedNode),
            With<Self>,
        >,
    ) {
        let Ok((mut position, node)) = lists.single_mut() else {
            return;
        };
        let lines = match event.unit {
            MouseScrollUnit::Line => event.y * 24.,
            MouseScrollUnit::Pixel => event.y,
        };
        let range = (node.content_size().y - node.size().y).max(0.)
            * node.inverse_scale_factor();
        position.y = (position.y - lines).clamp(0., range);
        event.propagate(false);
    }
}

impl TitleBuilder<'_, '_, '_> {
    /// The translation of `key` in the player's language.
    fn text(&self, key: &'static str) -> &str {
        self.translations.text(self.locale, key)
    }

    /// Places the game's name above a mist-grey panel titled `title`.
    fn screen(&mut self, title: &'static str, width: f32) -> GlassScreen {
        let screen =
            GlassScreen::spawn(self.commands, "Title screen", title, px(width));
        let logo = self
            .commands
            .spawn((
                Text::new("VOXEL HORIZON"),
                TextFont::from_font_size(38.),
                TextColor(TEXT_BRIGHT),
            ))
            .id();
        self.commands
            .entity(screen.overlay)
            .insert((
                TitleScreen,
                DespawnOnExit(GameState::Title),
                // Replace the modal scrim so the full-screen mist colors come through.
                BackgroundColor(Color::NONE),
                BackgroundGradient::from(LinearGradient::to_bottom(vec![
                    ColorStop::new(
                        Color::srgb_u8(0xCD, 0xD6, 0xDE),
                        percent(0),
                    ),
                    ColorStop::new(
                        Color::srgb_u8(0xB4, 0xBF, 0xC9),
                        percent(50),
                    ),
                    ColorStop::new(
                        Color::srgb_u8(0x98, 0xA4, 0xAE),
                        percent(100),
                    ),
                ])),
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100),
                    height: percent(100),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    row_gap: px(28),
                    ..default()
                },
            ))
            .insert_children(0, &[logo]);
        screen
    }

    /// A line on `panel` saying what went wrong, when something did.
    fn problem(&mut self, panel: Entity, problem: Option<&str>) {
        if let Some(problem) = problem {
            self.commands.spawn((
                Text::new(problem),
                TextFont::from_font_size(13.),
                TextColor(WARNING),
                Node {
                    margin: UiRect::top(px(8)),
                    ..default()
                },
                ChildOf(panel),
            ));
        }
    }

    /// Adds left and right action groups to the page footer.
    fn buttons(
        &mut self,
        panel: Entity,
        groups: [&[(TitleAction, Skin, &'static str)]; 2],
    ) {
        let row = self
            .commands
            .spawn((
                Node {
                    justify_content: JustifyContent::SpaceBetween,
                    margin: UiRect::top(px(12)),
                    ..default()
                },
                ChildOf(panel),
            ))
            .id();
        // An empty left group keeps form actions aligned to the right.
        for buttons in groups {
            let group = self
                .commands
                .spawn((
                    Node {
                        column_gap: px(10),
                        ..default()
                    },
                    ChildOf(row),
                ))
                .id();
            for &(action, skin, key) in buttons {
                Skin::button_with(self.commands, skin, key)
                    .insert((action, ChildOf(group)));
            }
        }
    }

    /// When a world was last played, such as "5 minutes ago".
    fn ago(&self, last_played: u64) -> String {
        let seconds = Level::now().saturating_sub(last_played);
        let (key, count) = match seconds {
            0..60 => return self.text("title.ago.now").to_owned(),
            60..3_600 => ("title.ago.minutes", seconds / 60),
            3_600..86_400 => ("title.ago.hours", seconds / 3_600),
            _ => ("title.ago.days", seconds / 86_400),
        };
        self.text(key).replace("%s", &count.to_string())
    }

    /// The world list: each world's name above its folder, last play and seed.
    fn worlds(
        &mut self,
        worlds: &[(PathBuf, Result<Level, SaveError>)],
        chosen: usize,
        problem: Option<&str>,
        multiplayer: bool,
        saved_worlds: bool,
    ) {
        let screen = self.screen("title.worlds", 640.);
        let list = self
            .commands
            .spawn((
                WorldList,
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(6),
                    min_height: px(120),
                    max_height: vh(45),
                    overflow: Overflow::scroll_y(),
                    ..default()
                },
                ChildOf(screen.panel),
            ))
            .observe(WorldList::scroll)
            .id();
        for (index, (dir, level)) in worlds.iter().enumerate() {
            let folder = dir.file_name().unwrap_or_default().to_string_lossy();
            let (name, detail) = match level {
                Ok(level) => {
                    let mut detail = vec![
                        self.ago(level.last_played),
                        self.text("title.seed_of")
                            .replace("%s", &level.seed.to_string()),
                    ];
                    // A folder differs from its world's name only when renamed or numbered.
                    if *folder != level.name {
                        detail.insert(0, folder.to_string());
                    }
                    (level.name.clone(), detail.join(" · "))
                },
                Err(error) => (
                    folder.to_string(),
                    format!("{}: {error}", self.text("title.unreadable")),
                ),
            };
            self.commands.spawn((
                PressButton,
                TitleAction::Choose(index),
                Skin::Entry(index == chosen),
                Node {
                    flex_direction: FlexDirection::Column,
                    flex_shrink: 0.,
                    row_gap: px(2),
                    padding: UiRect::axes(px(14), px(9)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                ChildOf(list),
                children![
                    (
                        Text::new(name),
                        TextFont::from_font_size(15.),
                        TextColor(TEXT_BRIGHT),
                        Pickable::IGNORE,
                    ),
                    (
                        Text::new(detail),
                        TextFont::from_font_size(12.),
                        TextColor(TEXT_DIM),
                        Pickable::IGNORE,
                    ),
                ],
            ));
        }
        if worlds.is_empty() {
            self.commands.spawn((
                LocalizedText("title.empty"),
                TextFont::from_font_size(14.),
                TextColor(TEXT_DIM),
                Node {
                    margin: UiRect::all(px(12)),
                    ..default()
                },
                ChildOf(list),
            ));
        }
        self.problem(screen.panel, problem);
        let mut left = Vec::new();
        if saved_worlds {
            left.push((TitleAction::New, Skin::Secondary, "title.new"));
        }
        if multiplayer {
            left.push((
                TitleAction::Multiplayer,
                Skin::Secondary,
                "title.multiplayer",
            ));
        }
        let mut right = vec![(TitleAction::Quit, Skin::Ghost, "title.quit")];
        if !worlds.is_empty() {
            left.insert(0, (TitleAction::Play, Skin::Primary, "title.play"));
            right
                .insert(0, (TitleAction::Delete, Skin::Danger, "title.delete"));
        }
        self.buttons(screen.panel, [&left, &right]);
    }

    /// A labelled text field on `panel` holding `value`, with an optional hint below.
    fn field(
        &mut self,
        panel: Entity,
        field: FormField,
        (label, hint): (&'static str, Option<&'static str>),
        value: &str,
    ) {
        self.commands.spawn((
            LocalizedText(label),
            TextFont::from_font_size(13.),
            TextColor(TEXT),
            Node {
                margin: UiRect::new(px(0), px(0), px(10), px(4)),
                ..default()
            },
            ChildOf(panel),
        ));
        let mut input = self.commands.spawn((
            field,
            TextInput,
            EditableText {
                // Vanilla limit on world names.
                max_characters: Some(if field == FormField::Address {
                    64
                } else {
                    32
                }),
                ..EditableText::new(value)
            },
            TextLayout::no_wrap(),
            TextFont::from_font_size(16.),
            TextColor(TEXT_BRIGHT),
            TextCursorStyle {
                color: TEXT_BRIGHT,
                ..default()
            },
            Skin::Field,
            Node {
                width: percent(100),
                padding: UiRect::axes(px(10), px(6)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            ChildOf(panel),
        ));
        if field == FormField::Name {
            input.insert(AutoFocus);
        }
        if let Some(hint) = hint {
            self.commands.spawn((
                LocalizedText(hint),
                TextFont::from_font_size(12.),
                TextColor(TEXT_DIM),
                Node {
                    margin: UiRect::top(px(4)),
                    ..default()
                },
                ChildOf(panel),
            ));
        }
    }

    /// Shows the endpoint and player name used for direct multiplayer connections.
    fn join(&mut self, addr: &str, name: &str, problem: Option<&str>) {
        let screen = self.screen("title.multiplayer", 520.);
        self.field(
            screen.panel,
            FormField::Address,
            ("title.address", None),
            addr,
        );
        self.field(
            screen.panel,
            FormField::Name,
            ("title.player_name", None),
            name,
        );
        self.problem(screen.panel, problem);
        self.buttons(
            screen.panel,
            [
                &[],
                &[
                    (TitleAction::Back, Skin::Ghost, "title.back"),
                    (TitleAction::Connect, Skin::Primary, "title.connect"),
                ],
            ],
        );
    }

    /// The new world form: its name and seed.
    fn create(&mut self, name: &str, seed: &str, problem: Option<&str>) {
        let screen = self.screen("title.new", 520.);
        self.field(screen.panel, FormField::Name, ("title.name", None), name);
        self.field(
            screen.panel,
            FormField::Seed,
            ("title.seed", Some("title.seed_hint")),
            seed,
        );
        self.problem(screen.panel, problem);
        self.buttons(
            screen.panel,
            [
                &[],
                &[
                    (TitleAction::Back, Skin::Ghost, "title.cancel"),
                    (TitleAction::Create, Skin::Primary, "title.create"),
                ],
            ],
        );
    }

    /// Asks whether to delete the world called `name`.
    fn delete(&mut self, name: &str) {
        let screen = self.screen("title.delete_world", 500.);
        let warning = self.text("title.delete_warning").replace("%s", name);
        self.commands.spawn((
            LocalizedText("title.delete_question"),
            TextFont::from_font_size(16.),
            TextColor(TEXT_BRIGHT),
            Node {
                margin: UiRect::vertical(px(8)),
                ..default()
            },
            ChildOf(screen.panel),
        ));
        self.commands.spawn((
            Text::new(warning),
            TextFont::from_font_size(13.),
            TextColor(TEXT_DIM),
            ChildOf(screen.panel),
        ));
        self.buttons(
            screen.panel,
            [
                &[],
                &[
                    (TitleAction::Back, Skin::Secondary, "title.cancel"),
                    (TitleAction::ConfirmDelete, Skin::Danger, "title.delete"),
                ],
            ],
        );
    }
}

/// The title screen, shown once content has loaded when [`voxel_state::AfterLoading`]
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
                Update,
                TitleMenu::notice
                    .before(TitleMenu::show)
                    .run_if(in_state(GameState::Title))
                    .run_if(resource_exists::<TitlePage>),
            )
            .add_systems(
                Update,
                TitleMenu::show
                    .run_if(in_state(GameState::Title))
                    .run_if(resource_exists_and_changed::<TitlePage>),
            );
    }
}
