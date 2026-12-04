//! Drop-down lists for the language and font choices.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::text::FontCx;
use bevy::ui_widgets::{Button as PressButton, ScrollArea};
use voxel_assets::Translations;

use super::controls::{CONTROL, SettingControl};
use super::skin::Skin;
use super::{GameSettings, LocalizedText};
use crate::theme::{ACCENT, EDGE, GLOW, POPUP, TEXT};

/// The choices that open above a drop-down control, filled only while open.
#[derive(Component)]
pub(super) struct OptionList(SettingControl);

impl OptionList {
    /// Adds `control`'s hidden list to `row`. It opens upward over the rows above, so the
    /// panel keeps its size on small windows.
    pub(super) fn spawn(
        commands: &mut Commands<'_, '_>,
        row: Entity,
        control: SettingControl,
    ) {
        commands.spawn((
            Self(control),
            ScrollArea,
            ZIndex(1),
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                // Lines up with the control inside the row's padding.
                right: px(10),
                bottom: percent(100),
                width: px(CONTROL),
                max_height: px(220),
                flex_direction: FlexDirection::Column,
                overflow: Overflow {
                    x: OverflowAxis::Clip,
                    y: OverflowAxis::Scroll,
                },
                padding: UiRect::all(px(4)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(4)),
                ..default()
            },
            BackgroundColor(POPUP),
            BorderColor::all(EDGE),
            BoxShadow::new(GLOW, px(0), px(0), px(0), px(14)),
            ChildOf(row),
        ));
    }
}

/// One entry of an open list; the empty value follows the system.
#[derive(Component)]
pub(super) struct Choice {
    pub(super) control: SettingControl,
    pub(super) value: String,
}

/// The drop-down lists and the installed font families they can show.
#[derive(SystemParam)]
pub(super) struct OptionLists<'w, 's> {
    pub(super) commands: Commands<'w, 's>,
    fonts: Option<ResMut<'w, FontCx>>,
    lists: Query<'w, 's, (Entity, &'static OptionList, &'static mut Node)>,
}

impl OptionLists<'_, '_> {
    /// Opens `control`'s list with the current choice lit, closing any other; a second press
    /// closes it.
    pub(super) fn toggle(
        &mut self,
        control: SettingControl,
        settings: &GameSettings,
        translations: &Translations,
    ) {
        let was_open = self.lists.iter().any(|(_, list, node)| {
            list.0 == control && node.display != Display::None
        });
        self.close();
        if was_open {
            return;
        }
        let (system, current, entries): (_, _, Vec<(String, String)>) =
            if control == SettingControl::Language {
                (
                    "settings.language.system",
                    &settings.language,
                    translations
                        .languages()
                        .map(|(code, name)| (code.to_owned(), name.to_owned()))
                        .collect(),
                )
            } else {
                (
                    "settings.font.system",
                    &settings.font,
                    self.families()
                        .into_iter()
                        .map(|f| (f.clone(), f))
                        .collect(),
                )
            };
        let Some(list) = self
            .lists
            .iter_mut()
            .find(|(_, list, _)| list.0 == control)
            .map(|(list, _, mut node)| {
                node.display = Display::Flex;
                list
            })
        else {
            return;
        };
        tracing::info!("{:?} list shows {} choices", control, entries.len());
        let label = self.commands.spawn(LocalizedText(system)).id();
        self.add(list, control, String::new(), label, current.is_empty());
        for (value, name) in entries {
            let label = self.commands.spawn(Text::new(name)).id();
            let lit = *current == value;
            self.add(list, control, value, label, lit);
        }
    }

    /// Hides every open list and drops its entries.
    pub(super) fn close(&mut self) {
        for (list, _, mut node) in &mut self.lists {
            if node.display != Display::None {
                node.display = Display::None;
                self.commands.entity(list).despawn_related::<Children>();
            }
        }
    }

    /// Installed font families, sorted without repeats.
    fn families(&mut self) -> Vec<String> {
        let mut families: Vec<String> = self
            .fonts
            .as_mut()
            .map(|fonts| {
                fonts
                    .bypass_change_detection()
                    .collection
                    .family_names()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        families.sort_unstable();
        families.dedup();
        families
    }

    /// Appends an entry showing `label` to `list`, in accent color when it is the current choice.
    fn add(
        &mut self,
        list: Entity,
        control: SettingControl,
        value: String,
        label: Entity,
        current: bool,
    ) {
        self.commands.entity(label).insert((
            TextFont::from_font_size(14.),
            TextColor(if current { ACCENT } else { TEXT }),
            TextLayout::no_wrap(),
            Pickable::IGNORE,
        ));
        self.commands
            .spawn((
                PressButton,
                Name::new(format!("{control:?} choice {value}")),
                Choice { control, value },
                Skin::Choice,
                Node {
                    padding: UiRect::axes(px(8), px(5)),
                    flex_shrink: 0.,
                    border_radius: BorderRadius::all(px(3)),
                    ..default()
                },
                ChildOf(list),
            ))
            .add_child(label);
    }
}
