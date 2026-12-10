//! The knapping screen: the recipe list while choosing, then a line of progress over the
//! flake while striking.

use bevy::prelude::*;
use bevy::ui_widgets::Button as PressButton;
use voxel_assets::{GameState, Items, KnappingRecipes, Translations};

use super::Knapping;
use crate::interaction::Clicks;
use crate::settings::LocalizedText;
use crate::theme::{EDGE, FIELD, GlassScreen, TEXT, TEXT_DIM, glass};
use crate::{GameSettings, HotbarSelection, Inventory};

/// Root of the knapping screen, which stays for the whole session.
#[derive(Component)]
pub(super) struct KnappingPanel;

/// The recipe list, replaced by the progress line once a recipe is chosen.
#[derive(Component)]
pub(super) struct KnapPicker;

/// A recipe button: the recipe's index in the pack's knapping recipes.
#[derive(Clone, Copy, Component)]
pub(super) struct KnapChoice(pub(super) usize);

/// The progress label and the remaining cell count it shows. Every session spawns a fresh
/// label, so the count alone tells whether the text is current.
#[derive(Component, Default)]
pub(super) struct KnapProgress {
    displayed: Option<u32>,
}

impl KnappingPanel {
    /// Spawns the screen with one button per `(recipe, icon, name)` entry.
    pub(super) fn spawn(
        commands: &mut Commands<'_, '_>,
        entries: &[(usize, Option<Handle<Image>>, String)],
    ) -> Entity {
        let root = commands
            .spawn((
                Self,
                Name::new("Knapping screen"),
                DespawnOnExit(GameState::InGame),
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100),
                    height: percent(100),
                    ..default()
                },
            ))
            .id();
        let screen = GlassScreen::spawn(
            commands,
            "Knapping recipes",
            "knapping.title",
            Val::Auto,
        );
        commands
            .entity(screen.overlay)
            .insert((KnapPicker, ChildOf(root)));
        let row = commands
            .spawn((
                Node {
                    column_gap: px(10),
                    padding: UiRect::vertical(px(8)),
                    ..default()
                },
                ChildOf(screen.panel),
            ))
            .id();
        for (index, icon, name) in entries {
            let button = commands
                .spawn((
                    PressButton,
                    KnapChoice(*index),
                    Name::new(format!("Knapping recipe {index}")),
                    Node {
                        width: px(96),
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        row_gap: px(4),
                        padding: UiRect::all(px(6)),
                        border: UiRect::all(px(1)),
                        border_radius: BorderRadius::all(px(4)),
                        ..default()
                    },
                    BackgroundColor(FIELD),
                    BorderColor::all(EDGE),
                    ChildOf(row),
                ))
                .id();
            if let Some(icon) = icon {
                commands.spawn((
                    ImageNode::new(icon.clone()),
                    Pickable::IGNORE,
                    Node {
                        width: px(48),
                        height: px(48),
                        ..default()
                    },
                    ChildOf(button),
                ));
            }
            commands.spawn((
                Text::new(name.clone()),
                TextFont::from_font_size(13.),
                TextColor(TEXT),
                Pickable::IGNORE,
                ChildOf(button),
            ));
        }
        root
    }

    /// Adds the progress line at the top of the screen under `root`; its text follows the
    /// flake each frame.
    pub(super) fn progress(commands: &mut Commands<'_, '_>, root: Entity) {
        commands.spawn((
            Name::new("Knapping progress"),
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                top: px(24),
                left: percent(50),
                padding: UiRect::axes(px(14), px(6)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            UiTransform::from_translation(Val2::percent(-50., 0.)),
            glass(12.),
            ChildOf(root),
            children![(
                KnapProgress::default(),
                Text::default(),
                TextFont::from_font_size(15.),
                TextColor(TEXT),
            )],
        ));
    }
}

/// The line under the crosshair inviting a right click to knap.
#[derive(Component)]
pub(super) struct KnappingHint;

impl KnappingHint {
    /// Spawns the hint, hidden until both hands hold knappable stones.
    pub(super) fn spawn(mut commands: Commands<'_, '_>) {
        commands.spawn((
            Self,
            Name::new("Knapping hint"),
            DespawnOnExit(GameState::InGame),
            Pickable::IGNORE,
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                top: percent(54),
                left: percent(50),
                ..default()
            },
            UiTransform::from_translation(Val2::percent(-50., 0.)),
            LocalizedText("knapping.hint"),
            TextFont::from_font_size(14.),
            TextColor(TEXT_DIM),
            // Bevy's default 4 px offset reads as a second line of text at this size.
            TextShadow {
                offset: Vec2::ONE,
                ..default()
            },
        ));
    }

    /// Shows the hint while both hands hold stones a recipe takes, the crosshair is on the
    /// open sky, no screen is open and no knapping is under way.
    pub(super) fn follow(
        inventory: Res<'_, Inventory>,
        selection: Res<'_, HotbarSelection>,
        recipes: Option<Res<'_, KnappingRecipes>>,
        clicks: Clicks<'_, '_>,
        state: Res<'_, Knapping>,
        mut hint: Single<'_, '_, &mut Visibility, With<Self>>,
    ) {
        let shown = !state.is_active()
            && clicks.aims_at_air()
            && recipes.is_some_and(|recipes| {
                recipes.allows(inventory.hands(&selection))
            });
        hint.set_if_neq(if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

impl KnapProgress {
    /// Writes "result · n left · Esc to cancel" into the progress line while striking.
    pub(super) fn refresh(
        state: Res<'_, Knapping>,
        recipes: Option<Res<'_, KnappingRecipes>>,
        items: Option<Res<'_, Items>>,
        translations: Res<'_, Translations>,
        settings: Res<'_, GameSettings>,
        mut labels: Query<'_, '_, (&mut Self, &mut Text)>,
    ) {
        let Some((_, work, recipe)) = state.work(recipes.as_deref()) else {
            return;
        };
        let Ok((mut label, mut text)) = labels.single_mut() else {
            return;
        };
        let remaining = recipe.pattern.remaining(work.removed);
        // A new blow or a moving cursor leaves the localized string intact until a cell
        // actually comes off.
        if label.displayed == Some(remaining)
            && !settings.is_changed()
            && !translations.is_changed()
            && !recipes.as_ref().is_some_and(Res::is_changed)
            && !items.as_ref().is_some_and(Res::is_changed)
        {
            return;
        }
        label.displayed = Some(remaining);
        let locale = settings.locale(&translations);
        let name = items
            .as_deref()
            .and_then(|items| {
                translations.name_of(locale, items, recipe.result.item)
            })
            .unwrap_or_default();
        let left = translations
            .text(locale, "knapping.left")
            .replace("%s", &remaining.to_string());
        text.set_if_neq(Text(format!(
            "{name} · {left} · {}",
            translations.text(locale, "knapping.cancel")
        )));
    }
}
