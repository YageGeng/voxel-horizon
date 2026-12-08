//! The knapping screen: the recipe list while choosing, then a line of progress over the
//! flake while striking.

use bevy::prelude::*;
use bevy::ui_widgets::Button as PressButton;
use voxel_assets::{GameState, Items, KnappingRecipes, Translations};

use super::Knapping;
use crate::avatar::Hand;
use crate::interaction::Clicks;
use crate::settings::LocalizedText;
use crate::theme::{EDGE, FIELD, GlassScreen, TEXT, TEXT_DIM, glass};
use crate::{GameSettings, HotbarSelection, Inventory};

/// Root of the knapping screen, which stays for the whole session.
#[derive(Component)]
pub(crate) struct KnappingPanel;

/// The recipe list, replaced by the progress line once a recipe is chosen.
#[derive(Component)]
pub(crate) struct KnapPicker;

/// A recipe button: the recipe's index in the pack's knapping recipes.
#[derive(Clone, Copy, Component)]
pub(crate) struct KnapChoice(pub(crate) usize);

/// The progress label and its displayed recipe index and remaining cell count.
#[derive(Component, Default)]
pub(crate) struct KnapProgress {
    displayed: Option<(usize, u32)>,
}

impl KnappingPanel {
    /// Spawns the screen with one button per `(recipe, icon, name)` entry.
    pub(crate) fn spawn(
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
    pub(crate) fn progress(commands: &mut Commands<'_, '_>, root: Entity) {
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
pub(crate) struct KnappingHint;

impl KnappingHint {
    /// Spawns the hint, hidden until both hands hold knappable stones.
    pub(crate) fn spawn(mut commands: Commands<'_, '_>) {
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
            TextShadow::default(),
        ));
    }

    /// Shows the hint while both hands hold stones a recipe takes, the crosshair is on the
    /// open sky, no screen is open and no knapping is under way.
    pub(crate) fn follow(
        inventory: Res<'_, Inventory>,
        selection: Res<'_, HotbarSelection>,
        recipes: Option<Res<'_, KnappingRecipes>>,
        clicks: Clicks<'_, '_>,
        state: Res<'_, Knapping>,
        mut hint: Single<'_, '_, &mut Visibility, With<Self>>,
    ) {
        let held = |hand| inventory.held(hand, &selection);
        let shown = !state.is_active()
            && clicks.aims_at_air()
            && match (held(Hand::Main), held(Hand::Off), recipes) {
                (Some(main), Some(off), Some(recipes)) => {
                    recipes.for_hands(main, off).next().is_some()
                }
                _ => false,
            };
        hint.set_if_neq(if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

impl KnapProgress {
    /// Writes "result · n left · Esc to cancel" into the progress line while striking.
    pub(crate) fn refresh(
        state: Res<'_, Knapping>,
        recipes: Option<Res<'_, KnappingRecipes>>,
        items: Option<Res<'_, Items>>,
        translations: Res<'_, Translations>,
        settings: Res<'_, GameSettings>,
        mut labels: Query<'_, '_, (&mut Self, &mut Text)>,
    ) {
        let Knapping::Striking(_, work) = *state else {
            return;
        };
        let Some(recipes) = recipes else { return };
        let Some(recipe) = recipes.0.get(work.recipe) else {
            return;
        };
        let Ok((mut label, mut text)) = labels.single_mut() else {
            return;
        };
        let remaining = recipe.pattern.remaining(work.removed);
        let progress = (work.recipe, remaining);
        // Every session creates a fresh progress label. A new blow or a moving cursor
        // leaves the localized string intact until a cell actually comes off.
        if label.displayed == Some(progress)
            && !settings.is_changed()
            && !translations.is_changed()
            && !recipes.is_changed()
            && !items.as_ref().is_some_and(Res::is_changed)
        {
            return;
        }
        label.displayed = Some(progress);
        let locale = settings.locale(&translations);
        let name = items
            .as_deref()
            .and_then(|items| items.0.get(recipe.result.item))
            .map(|def| translations.item_name(locale, def))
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
