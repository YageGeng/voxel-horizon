//! The player model screen: a panel on the left listing the models by pack, the worn one's
//! credits and texture, while the camera turns to face the player so the world shows the
//! model on the right.

use bevy::ecs::system::SystemParam;
use bevy::picking::events::PointerClick;
use bevy::prelude::*;
use bevy::ui_widgets::{Activate, Button as PressButton};
use voxel_assets::Translations;

use super::assets::AvatarAssets;
use super::library::AvatarLibrary;
use super::rig::AvatarRoot;
use crate::menu::{InventoryMenu, MenuControls, Screen};
use crate::settings::{CycleClick, Skin};
use crate::theme::{ACCENT, GlassScreen, TEXT, TEXT_BRIGHT, TEXT_DIM, WARNING};
use crate::{
    CameraMode, GameSettings, LocalizedText, PlayerView, ViewToRestore,
};

/// Asks for the model screen, from the Y key or the settings screen's button.
#[derive(Event)]
pub(crate) struct OpenAvatarScreen;

/// Root of the open model screen.
#[derive(Component)]
pub(super) struct AvatarScreen;

/// The part of the screen that follows the models and the choice: rebuilt when they change.
#[derive(Component)]
pub(super) struct AvatarBody;

/// An input on the model screen.
#[derive(Clone, Component, Debug, Eq, PartialEq)]
pub(super) enum AvatarControl {
    /// Wears the model with this id.
    Entry(String),
    /// Steps the worn model's texture forward on a left click and back on a right click.
    Texture,
    /// Lists the models again.
    Refresh,
    /// Opens the model folder in the desktop's file manager.
    OpenFolder,
}

/// What opening the model screen reads and changes.
#[derive(SystemParam)]
pub(super) struct ScreenContext<'w, 's> {
    menu: ResMut<'w, InventoryMenu>,
    controls: MenuControls<'w, 's>,
    view: ResMut<'w, PlayerView>,
    restore: ResMut<'w, ViewToRestore>,
    library: ResMut<'w, AvatarLibrary>,
    settings: Res<'w, GameSettings>,
    translations: Res<'w, Translations>,
    commands: Commands<'w, 's>,
}

impl AvatarScreen {
    /// Y asks for the model screen while playing with the player camera.
    pub(super) fn hotkey(
        keys: Res<'_, ButtonInput<KeyCode>>,
        mode: Res<'_, CameraMode>,
        mut commands: Commands<'_, '_>,
    ) {
        if keys.just_pressed(KeyCode::KeyY) && *mode == CameraMode::Player {
            commands.trigger(OpenAvatarScreen);
        }
    }

    /// Opens the screen in place of the settings, lists the models afresh and turns the
    /// camera to face the player; the view goes back when the screen closes.
    pub(super) fn open(
        _event: On<'_, '_, OpenAvatarScreen>,
        mut ctx: ScreenContext<'_, '_>,
    ) {
        if matches!(ctx.menu.screen(), Some(Screen::Settings(_))) {
            ctx.menu.close(&mut ctx.controls);
        }
        if ctx.menu.is_open() {
            return;
        }
        ctx.library.rescan(ctx.settings.locale(&ctx.translations));
        let screen = GlassScreen::spawn(
            &mut ctx.commands,
            "Avatar screen",
            "avatar.title",
            px(400),
        );
        // No backdrop and the panel at the left, so the model shows on the right.
        ctx.commands.entity(screen.overlay).insert((
            Self,
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::FlexStart,
                padding: UiRect::left(px(32)),
                ..default()
            },
            BackgroundColor(Color::NONE),
        ));
        ctx.commands.spawn((
            AvatarBody,
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(2),
                max_height: vh(70),
                overflow: Overflow::scroll_y(),
                ..default()
            },
            ChildOf(screen.panel),
        ));
        let footer = ctx
            .commands
            .spawn((
                Node {
                    column_gap: px(10),
                    margin: UiRect::top(px(10)),
                    ..default()
                },
                ChildOf(screen.panel),
            ))
            .id();
        for (control, key, name) in [
            (AvatarControl::Refresh, "avatar.refresh", "Avatar refresh"),
            (
                AvatarControl::OpenFolder,
                "avatar.open_folder",
                "Avatar open folder",
            ),
        ] {
            let button = Skin::button(&mut ctx.commands, key)
                .insert((control, Name::new(name)))
                .id();
            ctx.commands.entity(footer).add_child(button);
        }
        ctx.menu
            .open_with(&mut ctx.controls, Screen::Avatar, screen.overlay);
        // A view still waiting to be put back is the one from before any screen.
        ctx.restore.0.get_or_insert(*ctx.view);
        *ctx.view = PlayerView::Front;
        tracing::info!("opened the player model screen");
    }

    /// Puts the view from before the screen back once it has closed.
    pub(super) fn restore_view(
        menu: Res<'_, InventoryMenu>,
        mut restore: ResMut<'_, ViewToRestore>,
        mut view: ResMut<'_, PlayerView>,
    ) {
        if restore.0.is_none() || menu.screen() == Some(Screen::Avatar) {
            return;
        }
        if let Some(before) = restore.0.take() {
            *view = before;
        }
    }

    /// Lists the models by pack, then the worn model's credits, texture and the last error.
    pub(super) fn rebuild(
        library: Res<'_, AvatarLibrary>,
        translations: Res<'_, Translations>,
        assets: Res<'_, AvatarAssets>,
        settings: Res<'_, GameSettings>,
        bodies: Query<'_, '_, Entity, With<AvatarBody>>,
        mut commands: Commands<'_, '_>,
    ) {
        let Ok(body) = bodies.single() else {
            return;
        };
        let locale = settings.locale(&translations);
        commands.entity(body).despawn_children();
        let worn = assets.rig.as_ref().map(|rig| rig.id.as_str());
        let groups =
            std::iter::once(None).chain((0..library.packs().len()).map(Some));
        for group in groups {
            let entries: Vec<_> = library
                .entries()
                .iter()
                .filter(|entry| entry.pack == group)
                .collect();
            if entries.is_empty() {
                continue;
            }
            if let Some(pack) = group.and_then(|pack| library.packs().get(pack))
            {
                commands.spawn((
                    Text::new(pack.name.clone()),
                    TextFont::from_font_size(12.),
                    TextColor(ACCENT),
                    Node {
                        margin: UiRect::top(px(6)),
                        ..default()
                    },
                    ChildOf(body),
                ));
            }
            for entry in entries {
                let row = commands
                    .spawn((
                        PressButton,
                        AvatarControl::Entry(entry.id.clone()),
                        Name::new(format!("Avatar entry {}", entry.id)),
                        Skin::Entry(worn == Some(entry.id.as_str())),
                        Node {
                            flex_direction: FlexDirection::Column,
                            padding: UiRect::axes(px(10), px(4)),
                            border: UiRect::left(px(2)),
                            border_radius: BorderRadius::all(px(4)),
                            ..default()
                        },
                        ChildOf(body),
                    ))
                    .id();
                let (name, color) = match &entry.meta {
                    Ok(meta) if !meta.metadata.name.is_empty() => {
                        (meta.metadata.name.clone(), TEXT_BRIGHT)
                    },
                    Ok(_) => (entry.id.clone(), TEXT_BRIGHT),
                    Err(_) => (entry.id.clone(), TEXT_DIM),
                };
                commands.spawn((
                    Text::new(name),
                    TextFont::from_font_size(15.),
                    TextColor(color),
                    Pickable::IGNORE,
                    ChildOf(row),
                ));
                let line = commands
                    .spawn((
                        Node {
                            column_gap: px(6),
                            ..default()
                        },
                        Pickable::IGNORE,
                        ChildOf(row),
                    ))
                    .id();
                let small = || {
                    (
                        TextFont::from_font_size(12.),
                        TextColor(TEXT_DIM),
                        Pickable::IGNORE,
                        ChildOf(line),
                    )
                };
                if library.loading() == Some(entry.id.as_str()) {
                    commands.spawn((LocalizedText("avatar.loading"), small()));
                }
                match &entry.meta {
                    Ok(meta) => {
                        commands.spawn((
                            Text::new(meta.metadata.authors.join(", ")),
                            small(),
                        ));
                    },
                    // Why it cannot be read, where hovering it would show a tooltip.
                    Err(error) => {
                        commands
                            .spawn((LocalizedText("avatar.broken"), small()));
                        commands.spawn((Text::new(error.clone()), small()));
                    },
                }
            }
        }
        Self::details(
            &library,
            &assets,
            &settings,
            locale,
            body,
            &mut commands,
        );
    }

    /// Appends the worn model's tips, credits and texture box, and the last error, to `body`.
    fn details(
        library: &AvatarLibrary,
        assets: &AvatarAssets,
        settings: &GameSettings,
        locale: &str,
        body: Entity,
        commands: &mut Commands<'_, '_>,
    ) {
        let label = |key| {
            (
                LocalizedText(key),
                TextFont::from_font_size(13.),
                TextColor(TEXT),
            )
        };
        if let Some(rig) = &assets.rig {
            let language = rig.pack.languages.select(locale);
            let metadata = rig.pack.metadata.localized(language);
            commands.spawn((
                Text::new(metadata.tips),
                TextFont::from_font_size(13.),
                TextColor(TEXT_DIM),
                Node {
                    margin: UiRect::top(px(10)),
                    ..default()
                },
                ChildOf(body),
            ));
            for (key, value) in [
                ("avatar.authors", metadata.authors.join(", ")),
                ("avatar.license", metadata.license),
            ] {
                commands.spawn((
                    Node {
                        column_gap: px(8),
                        ..default()
                    },
                    ChildOf(body),
                    children![
                        label(key),
                        (
                            Text::new(value),
                            TextFont::from_font_size(13.),
                            TextColor(TEXT_BRIGHT),
                        ),
                    ],
                ));
            }
            let row = commands
                .spawn((
                    Node {
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        margin: UiRect::top(px(6)),
                        ..default()
                    },
                    ChildOf(body),
                    children![label("avatar.texture")],
                ))
                .id();
            let stem = rig.texture_name(&settings.avatar.texture);
            let shown =
                language.text(&format!("files.player.texture.{stem}"), stem);
            let cycle = Skin::cycle(
                commands,
                (AvatarControl::Texture, Name::new("Avatar texture")),
                Text::new(shown),
            );
            commands.entity(row).add_child(cycle);
        }
        if let Some((id, error)) = library.error() {
            commands.spawn((
                Text::new(format!("{id}: {error}")),
                TextFont::from_font_size(13.),
                TextColor(WARNING),
                Node {
                    margin: UiRect::top(px(6)),
                    ..default()
                },
                ChildOf(body),
            ));
        }
    }

    /// Applies a press: wears a model, lists the models again or opens the model folder.
    pub(super) fn activate(
        event: On<'_, '_, Activate>,
        controls: Query<'_, '_, &AvatarControl>,
        mut library: ResMut<'_, AvatarLibrary>,
        assets: Res<'_, AvatarAssets>,
        settings: Res<'_, GameSettings>,
        translations: Res<'_, Translations>,
    ) {
        let Ok(control) = controls.get(event.entity) else {
            return;
        };
        match control {
            AvatarControl::Entry(id) => {
                let worn = assets.rig.as_ref().map(|rig| rig.id.as_str());
                let busy = library.loading().map_or(worn, Some);
                // Choosing what is already worn, or loading, does nothing.
                if busy != Some(id.as_str()) && !library.request(id) {
                    tracing::warn!("player model {} cannot be chosen", id);
                }
            },
            AvatarControl::Refresh => {
                library.rescan(settings.locale(&translations));
            },
            AvatarControl::OpenFolder => library.open_folder(),
            AvatarControl::Texture => {},
        }
    }

    /// Steps the worn model's texture forward on a left click and back on a right click.
    pub(super) fn click(
        event: On<'_, '_, PointerClick>,
        controls: Query<'_, '_, &AvatarControl>,
        assets: Res<'_, AvatarAssets>,
        mut settings: ResMut<'_, GameSettings>,
        mut materials: ResMut<'_, Assets<StandardMaterial>>,
        mut roots: Query<'_, '_, &mut AvatarRoot>,
    ) {
        if controls.get(event.entity) != Ok(&AvatarControl::Texture) {
            return;
        }
        let (Some(rig), Some(forward)) =
            (&assets.rig, event.button.cycle_forward())
        else {
            return;
        };
        let names: Vec<&str> =
            rig.textures.iter().map(|(name, _)| name.as_str()).collect();
        let shown = rig.texture_name(&settings.avatar.texture);
        let at = names.iter().position(|name| *name == shown).unwrap_or(0);
        let count = names.len().max(1);
        let next = (if forward { at + 1 } else { at + count - 1 }) % count;
        let Some(&next) = names.get(next) else {
            return;
        };
        rig.show_texture(next, &mut materials);
        for mut root in &mut roots {
            root.animator_mut().set_texture(next);
        }
        settings.avatar.texture = next.to_owned();
        tracing::info!("player model texture {}", next);
    }
}

impl AvatarLibrary {
    /// Opens the model folder in the desktop's file manager.
    fn open_folder(&self) {
        let Some(dir) = self.dir() else {
            tracing::warn!("there is no model folder to open");
            return;
        };
        let program = if cfg!(target_os = "windows") {
            "explorer"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        match std::process::Command::new(program).arg(dir).spawn() {
            // The opener exits once the file manager is up; reap it so it leaves no zombie.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            },
            Err(error) => tracing::warn!(
                "cannot open the model folder {}: {}",
                dir.display(),
                error
            ),
        }
    }
}
