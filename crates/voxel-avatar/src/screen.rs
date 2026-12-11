//! The player model screen: a panel on the left listing the models by pack, the worn one's
//! credits and texture, while the camera turns to face the player so the world shows the
//! model on the right.

use bevy::ecs::system::SystemParam;
use bevy::picking::events::PointerClick;
use bevy::prelude::*;
use bevy::ui_widgets::{Activate, Button as PressButton, ScrollArea};
use voxel_assets::Translations;
use voxel_ui::theme::{
    ACCENT, DIVIDER, EDGE, FIELD, GlassScreen, TEXT, TEXT_BRIGHT, TEXT_DIM,
    WARNING,
};
use voxel_ui::{
    CycleClick, GameSettings, LocalizedText, OpenAvatarScreen, Skin,
};

use super::assets::{AvatarAssets, AvatarRig};
use super::library::AvatarLibrary;
use super::rig::HasAvatar;
use voxel_player::{
    CameraMode, InventoryMenu, LocalPlayer, MenuControls, PlayerView, Screen,
    ViewToRestore,
};

const AVATAR_SCREEN: Screen = Screen::Modal("avatar");

/// Root of the open model screen.
#[derive(Component)]
pub(super) struct AvatarScreen;

/// The scrollable list of installed models.
#[derive(Component)]
pub(super) struct AvatarBody {
    details: Entity,
}

/// The worn model's details and texture control, pinned below the model list.
#[derive(Component)]
struct AvatarDetails;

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
            px(440),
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
                padding: UiRect::left(px(28)),
                ..default()
            },
            BackgroundColor(Color::NONE),
        ));
        let list = ctx
            .commands
            .spawn((
                ScrollArea,
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(4),
                    max_height: vh(42),
                    overflow: Overflow {
                        x: OverflowAxis::Clip,
                        y: OverflowAxis::Scroll,
                    },
                    ..default()
                },
                ChildOf(screen.panel),
            ))
            .id();
        ctx.commands.spawn((
            Node {
                height: px(1),
                margin: UiRect::vertical(px(10)),
                ..default()
            },
            BackgroundColor(DIVIDER),
            ChildOf(screen.panel),
        ));
        let details = ctx
            .commands
            .spawn((
                AvatarDetails,
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(6),
                    padding: UiRect::axes(px(12), px(10)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(8)),
                    ..default()
                },
                BackgroundColor(FIELD),
                BorderColor::all(EDGE),
                ChildOf(screen.panel),
            ))
            .id();
        ctx.commands.entity(list).insert(AvatarBody { details });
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
        for (control, skin, key, name) in [
            (
                AvatarControl::Refresh,
                Skin::Secondary,
                "avatar.refresh",
                "Avatar refresh",
            ),
            (
                AvatarControl::OpenFolder,
                Skin::Ghost,
                "avatar.open_folder",
                "Avatar open folder",
            ),
        ] {
            let button = Skin::button_with(&mut ctx.commands, skin, key)
                .insert((control, Name::new(name)))
                .id();
            ctx.commands.entity(footer).add_child(button);
        }
        ctx.menu
            .open_with(&mut ctx.controls, AVATAR_SCREEN, screen.overlay);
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
        if restore.0.is_none() || menu.screen() == Some(AVATAR_SCREEN) {
            return;
        }
        if let Some(before) = restore.0.take() {
            *view = before;
        }
    }

    /// Refreshes the model list and pinned details according to their inputs.
    pub(super) fn rebuild(
        (library, assets): (Res<'_, AvatarLibrary>, Res<'_, AvatarAssets>),
        (translations, settings): (
            Res<'_, Translations>,
            Res<'_, GameSettings>,
        ),
        bodies: Query<'_, '_, (Entity, Ref<'_, AvatarBody>)>,
        local: Query<'_, '_, &HasAvatar, With<LocalPlayer>>,
        mut last: Local<'_, (String, String, Option<String>)>,
        mut commands: Commands<'_, '_>,
    ) {
        let Ok((body, list)) = bodies.single() else {
            return;
        };
        let locale = settings.locale(&translations);
        let worn = local.single().ok();
        let texture = worn.map_or("", |worn| worn.texture.as_str());
        let model = worn.map(|worn| worn.model.as_str());
        let (last_locale, last_texture, last_model) = &mut *last;
        let list_dirty = list.is_added()
            || library.is_changed()
            || translations.is_changed()
            || model != last_model.as_deref()
            || locale != last_locale;

        // Keep the scrollable rows alive when only the pinned texture control changes.
        if list_dirty {
            locale.clone_into(last_locale);
            *last_model = model.map(str::to_owned);
            Self::rebuild_list(body, &library, model, &mut commands);
        }
        if list_dirty || texture != last_texture {
            texture.clone_into(last_texture);
            Self::details(
                &library,
                model.and_then(|id| assets.rigs.get(id)),
                texture,
                locale,
                list.details,
                &mut commands,
            );
        }
    }

    /// Replaces the scrollable rows, grouping them by pack and marking the worn model.
    fn rebuild_list(
        body: Entity,
        library: &AvatarLibrary,
        worn: Option<&str>,
        commands: &mut Commands<'_, '_>,
    ) {
        commands.entity(body).despawn_children();
        let groups =
            std::iter::once(None).chain((0..library.packs().len()).map(Some));
        for group in groups {
            let mut entries = library
                .entries()
                .iter()
                .filter(|entry| entry.pack == group)
                .map(|entry| (&entry.id, Some(&entry.meta)))
                // Uncached choices use the advertised ID until their credits arrive.
                .chain(library.downloadable.iter().filter(|_| group.is_none()).map(|id| (id, None)))
                .peekable();
            if entries.peek().is_none() {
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
            for (id, meta) in entries {
                let row = commands
                    .spawn((
                        PressButton,
                        AvatarControl::Entry(id.clone()),
                        Name::new(format!("Avatar entry {}", id)),
                        Skin::Entry(worn == Some(id.as_str())),
                        Node {
                            flex_direction: FlexDirection::Column,
                            flex_shrink: 0.,
                            padding: UiRect::axes(px(12), px(6)),
                            border: UiRect::all(px(1)),
                            border_radius: BorderRadius::all(px(6)),
                            ..default()
                        },
                        ChildOf(body),
                    ))
                    .id();
                let (name, color) = match meta {
                    Some(Ok(meta)) if !meta.metadata.name.is_empty() => {
                        (meta.metadata.name.clone(), TEXT_BRIGHT)
                    },
                    Some(Ok(_)) | None => (id.clone(), TEXT_BRIGHT),
                    Some(Err(_)) => (id.clone(), TEXT_DIM),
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
                if library.local_loading() == Some(id.as_str()) {
                    commands.spawn((LocalizedText("avatar.loading"), small()));
                }
                match meta {
                    Some(Ok(meta)) => {
                        commands.spawn((
                            Text::new(meta.metadata.authors.join(", ")),
                            small(),
                        ));
                    },
                    // Why it cannot be read, where hovering it would show a tooltip.
                    None => {},
                    Some(Err(error)) => {
                        commands
                            .spawn((LocalizedText("avatar.broken"), small()));
                        commands.spawn((Text::new(error.clone()), small()));
                    },
                }
            }
        }
    }

    /// Replaces the pinned card's introduction, credits, texture control and error.
    fn details(
        library: &AvatarLibrary,
        rig: Option<&AvatarRig>,
        texture: &str,
        locale: &str,
        details: Entity,
        commands: &mut Commands<'_, '_>,
    ) {
        commands.entity(details).despawn_children();
        let label = |key| {
            (
                LocalizedText(key),
                TextFont::from_font_size(12.),
                TextColor(TEXT_DIM),
                TextLayout::no_wrap(),
            )
        };
        if let Some(rig) = rig {
            let language = rig.pack.languages.select(locale);
            let metadata = rig.pack.metadata.localized(language);
            if !metadata.tips.is_empty() {
                commands.spawn((
                    Text::new(metadata.tips),
                    TextFont::from_font_size(13.),
                    TextColor(TEXT),
                    TextLayout::new(Justify::Left, LineBreak::WordOrCharacter),
                    ChildOf(details),
                ));
            }
            for (key, value) in [
                ("avatar.authors", metadata.authors.join(", ")),
                ("avatar.license", metadata.license),
            ] {
                // Shape each label and value together so both wrap across the card.
                commands.spawn((
                    LocalizedText(key),
                    TextFont::from_font_size(12.),
                    TextColor(TEXT_DIM),
                    TextLayout::new(Justify::Left, LineBreak::WordOrCharacter),
                    ChildOf(details),
                    children![(
                        TextSpan::new(format!("  {value}")),
                        TextFont::from_font_size(12.),
                        TextColor(TEXT_BRIGHT),
                    )],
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
                    ChildOf(details),
                    children![label("avatar.texture")],
                ))
                .id();
            let stem = texture;
            let shown =
                language.text(&format!("files.player.texture.{stem}"), stem);
            // Leave room for the translated label beside the texture selector.
            let cycle = Skin::cycle_sized(
                commands,
                (AvatarControl::Texture, Name::new("Avatar texture")),
                Text::new(shown),
                200.,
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
                ChildOf(details),
            ));
        }
    }

    /// Applies a press: wears a model, lists the models again or opens the model folder.
    pub(super) fn activate(
        event: On<'_, '_, Activate>,
        controls: Query<'_, '_, &AvatarControl>,
        mut library: ResMut<'_, AvatarLibrary>,
        local: Query<'_, '_, &HasAvatar, With<LocalPlayer>>,
        mut settings: ResMut<'_, GameSettings>,
        translations: Res<'_, Translations>,
    ) {
        let Ok(control) = controls.get(event.entity) else {
            return;
        };
        match control {
            AvatarControl::Entry(id) => {
                // A remote choice requests server approval before downloading or wearing anything.
                if library.remote_active() {
                    if settings.avatar.model != *id {
                        settings.avatar.model.clone_from(id);
                        settings.avatar.texture.clear();
                    }
                    return;
                }
                let worn = local.single().ok().map(|worn| worn.model.as_str());
                let busy = library.local_loading().or(worn);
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
        local: Query<'_, '_, &HasAvatar, With<LocalPlayer>>,
    ) {
        if controls.get(event.entity) != Ok(&AvatarControl::Texture) {
            return;
        }
        let (Ok(worn), Some(forward)) =
            (local.single(), event.button.cycle_forward())
        else {
            return;
        };
        let Some(rig) = assets.rigs.get(&worn.model) else {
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
        // The appearance system propagates this choice to the local body's and arms' handles.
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
