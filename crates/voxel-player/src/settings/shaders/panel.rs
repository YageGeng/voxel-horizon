//! The shader settings screen, after Iris's shader options: a preset box with reset, tabs per
//! category, one row per option, edits marked against the picked preset, and a description
//! of the hovered option.

use bevy::picking::events::PointerClick;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui_widgets::{
    Activate, Button as PressButton, SliderValue, ValueChange,
};
use voxel_render::{AutoProfile, OptionDomain, OptionValue, ShaderOption};

use super::present::{ShaderCategory, ShaderPresentation};
use crate::menu::SettingsPage;
use crate::settings::controls::{CycleClick, SettingControl, ValueLabel};
use crate::settings::panel::SettingsView;
use crate::settings::skin::Skin;
use crate::settings::{GameSettings, LocalizedText};
use crate::theme::{
    ACCENT, DIVIDER, EDGE, FIELD, GlassScreen, TEXT, TEXT_BRIGHT, TEXT_DIM,
};

/// Root of the open shader settings screen, holding the shown tab.
#[derive(Component)]
pub(crate) struct ShaderPanel {
    tab: ShaderCategory,
}

/// A tab button choosing which category's rows show.
#[derive(Component)]
pub(in crate::settings) struct ShaderTab(ShaderCategory);

/// The row of an option, shown only under its tab.
#[derive(Component)]
pub(in crate::settings) struct ShaderRow(ShaderOption);

/// The input that edits an option: a cycle box, slider or switch.
#[derive(Component)]
pub(in crate::settings) struct ShaderControl(ShaderOption);

/// The text showing an option's value.
#[derive(Component)]
#[require(Text)]
pub(in crate::settings) struct ShaderValue(ShaderOption);

/// The line describing the hovered option.
#[derive(Component)]
#[require(Text)]
pub(in crate::settings) struct ShaderDescription;

/// The button restoring the picked preset.
#[derive(Component)]
pub(in crate::settings) struct ShaderReset;

/// The button returning to the main settings.
#[derive(Component)]
pub(in crate::settings) struct ShaderBack;

/// What a pressed entity on this screen may be.
type Pressable = (
    Option<&'static ShaderTab>,
    Option<&'static ShaderControl>,
    Has<ShaderReset>,
    Has<ShaderBack>,
);

impl ShaderPanel {
    /// Width of the tab column.
    const TABS: f32 = 156.;
    /// Suffix marking a value that differs from the picked preset.
    const EDITED: &str = " •";

    /// Builds the screen on its first tab; [`Self::show_tab`] hides the other tabs' rows and
    /// [`Self::sync`] fills in the values.
    pub(crate) fn spawn(commands: &mut Commands<'_, '_>) -> Entity {
        let screen = GlassScreen::spawn(
            commands,
            "Shader settings screen",
            "settings.shader.screen",
            px(800),
        );
        commands.entity(screen.overlay).insert(Self {
            tab: ShaderCategory::Lighting,
        });
        Self::header(commands, screen.panel);
        let body = commands
            .spawn((
                Node {
                    column_gap: px(16),
                    margin: UiRect::vertical(px(8)),
                    ..default()
                },
                ChildOf(screen.panel),
            ))
            .id();
        let tabs = commands
            .spawn((
                Node {
                    width: px(Self::TABS),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(4),
                    flex_shrink: 0.,
                    ..default()
                },
                ChildOf(body),
            ))
            .id();
        for category in ShaderCategory::ALL {
            let active = category == ShaderCategory::Lighting;
            commands.spawn((
                PressButton,
                ShaderTab(category),
                Skin::Tab(active),
                Name::new(format!("{category:?} tab")),
                Node {
                    padding: UiRect::axes(px(12), px(7)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                ChildOf(tabs),
                children![(
                    LocalizedText(category.key()),
                    TextFont::from_font_size(14.),
                    TextColor(if active { TEXT_BRIGHT } else { TEXT_DIM }),
                    Pickable::IGNORE,
                )],
            ));
        }
        let rows = commands
            .spawn((
                Node {
                    flex_grow: 1.,
                    flex_direction: FlexDirection::Column,
                    // Reserve enough room for the tallest tab so the panel stays centered.
                    min_height: px(324),
                    ..default()
                },
                ChildOf(body),
            ))
            .id();
        for option in ShaderOption::ALL {
            Self::row(commands, rows, option);
        }
        Self::footer(commands, screen.panel);
        screen.overlay
    }

    /// Groups the master switch separately from the preset and reset actions.
    fn header(commands: &mut Commands<'_, '_>, panel: Entity) {
        let toolbar = commands
            .spawn((
                Node {
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    column_gap: px(12),
                    padding: UiRect::axes(px(12), px(8)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                BackgroundColor(FIELD),
                BorderColor::all(EDGE),
                ChildOf(panel),
            ))
            .id();

        // The main settings align controls in a wide column. The toolbar uses the
        // switch's intrinsic width and a shorter preset field to fit both groups.
        let shaders = Skin::switch_inline(
            commands,
            (SettingControl::Shaders, Name::new("Shaders setting")),
        );
        commands
            .spawn((
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    ..default()
                },
                ChildOf(toolbar),
                children![(
                    LocalizedText("settings.shader"),
                    TextFont::from_font_size(14.),
                    TextColor(TEXT_BRIGHT),
                    TextLayout::no_wrap(),
                )],
            ))
            .add_child(shaders);

        let preset = Skin::cycle_sized(
            commands,
            (
                SettingControl::ShaderPreset,
                Name::new("ShaderPreset setting"),
            ),
            ValueLabel(SettingControl::ShaderPreset),
            210.,
        );
        let reset = Skin::button_sized(
            commands,
            Skin::Secondary,
            "settings.shader.reset",
            96.,
            32.,
        )
        .insert((ShaderReset, Name::new("Shader reset")))
        .id();
        commands
            .spawn((
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    ..default()
                },
                ChildOf(toolbar),
            ))
            .add_children(&[preset, reset]);
    }

    /// One option's row: its name and the input its domain calls for.
    fn row(
        commands: &mut Commands<'_, '_>,
        rows: Entity,
        option: ShaderOption,
    ) {
        let input = (
            ShaderControl(option),
            Name::new(format!("{option:?} shader option")),
        );
        let value = (
            ShaderValue(option),
            Name::new(format!("{option:?} shader value")),
        );
        let control = match option.domain() {
            OptionDomain::Choices(_) => Skin::cycle(commands, input, value),
            OptionDomain::Range { range, step } => {
                Skin::slider(commands, input, value, range, step)
            },
            OptionDomain::Flag => Skin::switch(commands, input),
        };
        commands
            .spawn((
                ShaderRow(option),
                Skin::Row,
                Name::new(format!("{option:?} shader row")),
                Node {
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::axes(px(10), px(3)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                ChildOf(rows),
                children![(
                    LocalizedText(option.key()),
                    TextFont::from_font_size(15.),
                    TextColor(TEXT),
                )],
            ))
            .add_child(control);
    }

    /// The description line over a separator, and the button back to the main settings.
    fn footer(commands: &mut Commands<'_, '_>, panel: Entity) {
        commands.spawn((
            Node {
                height: px(1),
                margin: UiRect::vertical(px(6)),
                ..default()
            },
            BackgroundColor(DIVIDER),
            ChildOf(panel),
        ));
        let back = Skin::button(commands, "settings.done")
            .insert((ShaderBack, Name::new("Shader back")))
            .id();
        commands
            .spawn((
                Node {
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    column_gap: px(12),
                    ..default()
                },
                ChildOf(panel),
                children![(
                    ShaderDescription,
                    TextFont::from_font_size(13.),
                    TextColor(TEXT_DIM),
                    Node {
                        flex_shrink: 1.,
                        ..default()
                    },
                )],
            ))
            .add_child(back);
    }

    /// Applies a press: a tab, a switch, reset, or the way back.
    pub(in crate::settings) fn activate(
        event: On<'_, '_, Activate>,
        pressed: Query<'_, '_, Pressable>,
        mut panels: Query<'_, '_, &mut Self>,
        mut settings: ResMut<'_, GameSettings>,
        auto: Res<'_, AutoProfile>,
        mut commands: Commands<'_, '_>,
    ) {
        let Ok((tab, control, reset, back)) = pressed.get(event.entity) else {
            return;
        };
        let auto = auto.0;
        // While shaders are off, the options and the preset stay as they are.
        let frozen = !settings.shaders.enabled;
        if let Some(&ShaderTab(category)) = tab {
            for mut panel in &mut panels {
                if panel.tab != category {
                    tracing::debug!(
                        "shader settings category changed from {:?} to {:?}",
                        panel.tab,
                        category
                    );
                    panel.tab = category;
                }
            }
        } else if let Some(&ShaderControl(option)) = control
            && !frozen
            && let OptionValue::Flag(on) =
                option.get(&settings.shaders.effective(auto))
        {
            settings.shaders.edit(auto, option, OptionValue::Flag(!on));
            tracing::info!("settings: shader {:?} {}", option, !on);
        } else if reset && !frozen {
            settings.shaders.reset(auto);
            tracing::info!("settings: shader options reset to their preset");
        } else if back {
            commands.trigger(SettingsPage::Main);
        }
    }

    /// Steps a choice forward on a left click and back on a right click.
    pub(in crate::settings) fn click(
        event: On<'_, '_, PointerClick>,
        controls: Query<'_, '_, &ShaderControl>,
        mut settings: ResMut<'_, GameSettings>,
        auto: Res<'_, AutoProfile>,
    ) {
        let Ok(&ShaderControl(option)) = controls.get(event.entity) else {
            return;
        };
        if !settings.shaders.enabled {
            return;
        }
        let auto = auto.0;
        let (
            OptionDomain::Choices(count),
            OptionValue::Index(index),
            Some(forward),
        ) = (
            option.domain(),
            option.get(&settings.shaders.effective(auto)),
            event.button.cycle_forward(),
        )
        else {
            return;
        };
        // Stepping back is stepping forward all the way around but once; `ShaderOption::set`
        // wraps the index.
        let next = index + if forward { 1 } else { count - 1 };
        settings
            .shaders
            .edit(auto, option, OptionValue::Index(next));
        tracing::info!("settings: shader {:?} choice {}", option, next % count);
    }

    /// Stores a slider's new position.
    pub(in crate::settings) fn slide(
        event: On<'_, '_, ValueChange<f32>>,
        controls: Query<'_, '_, &ShaderControl>,
        mut settings: ResMut<'_, GameSettings>,
        auto: Res<'_, AutoProfile>,
    ) {
        let Ok(&ShaderControl(option)) = controls.get(event.source) else {
            return;
        };
        if !settings.shaders.enabled {
            return;
        }
        settings
            .shaders
            .edit(auto.0, option, OptionValue::Number(event.value));
    }

    /// Shows only the current category's rows and updates the selected tab and its label.
    pub(in crate::settings) fn show_tab(
        panels: Query<'_, '_, Ref<'_, Self>>,
        mut rows: Query<'_, '_, (&ShaderRow, &mut Node)>,
        mut tabs: Query<'_, '_, (&ShaderTab, &Children, &mut Skin)>,
        mut labels: Query<'_, '_, &mut TextColor>,
    ) {
        let Some(panel) = panels.iter().find(|panel| panel.is_changed()) else {
            return;
        };
        for (tab, children, mut skin) in &mut tabs {
            let active = tab.0 == panel.tab;
            skin.set_if_neq(Skin::Tab(active));
            if let Some(&label) = children.first()
                && let Ok(mut color) = labels.get_mut(label)
            {
                color.set_if_neq(TextColor(if active {
                    TEXT_BRIGHT
                } else {
                    TEXT_DIM
                }));
            }
        }
        for (row, mut node) in &mut rows {
            let display = if row.0.category() == panel.tab {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != display {
                node.display = display;
            }
        }
    }

    /// Shows the options' values, marking those that differ from the picked preset, and dims
    /// them while shaders are off.
    pub(in crate::settings) fn sync(
        view: SettingsView<'_>,
        panels: Query<'_, '_, Ref<'_, Self>>,
        mut values: Query<'_, '_, (&ShaderValue, &mut Text, &mut TextColor)>,
        mut inputs: Query<
            '_,
            '_,
            (
                Entity,
                &ShaderControl,
                Option<&SliderValue>,
                Option<&mut Skin>,
            ),
        >,
        mut commands: Commands<'_, '_>,
    ) {
        if !(view.changed() || panels.iter().any(|panel| panel.is_added())) {
            return;
        }
        let auto = view.auto();
        let shaders = &view.settings().shaders;
        let (options, base) = (shaders.effective(auto), shaders.base(auto));
        for (entity, &ShaderControl(option), slider, skin) in &mut inputs {
            match option.get(&options) {
                OptionValue::Number(wanted) => {
                    if slider
                        .is_some_and(|s| (s.0 - wanted).abs() > f32::EPSILON)
                    {
                        commands.entity(entity).insert(SliderValue(wanted));
                    }
                },
                OptionValue::Flag(on) => {
                    if let Some(mut skin) = skin {
                        skin.set_if_neq(Skin::Switch(on));
                    }
                },
                OptionValue::Index(_) => {},
            }
        }
        for (&ShaderValue(option), mut text, mut color) in &mut values {
            let mut shown = match option.get(&options) {
                OptionValue::Index(i) => option
                    .choice_keys()
                    .get(i)
                    .map_or_else(String::new, |&key| view.text(key)),
                OptionValue::Number(value) => option.format().show(value),
                OptionValue::Flag(_) => String::new(),
            };
            let edited = option.get(&options) != option.get(&base);
            if edited {
                shown.push_str(Self::EDITED);
            }
            text.set_if_neq(Text(shown));
            color.set_if_neq(TextColor(if !shaders.enabled {
                TEXT_DIM
            } else if edited {
                ACCENT
            } else {
                TEXT_BRIGHT
            }));
        }
    }

    /// Dims the reset button's text while shaders are off, as it rests with the options it
    /// restores.
    pub(in crate::settings) fn dim_reset(
        view: SettingsView<'_>,
        panels: Query<'_, '_, Ref<'_, Self>>,
        resets: Query<'_, '_, &Children, With<ShaderReset>>,
        mut colors: Query<'_, '_, &mut TextColor>,
    ) {
        if !(view.changed() || panels.iter().any(|panel| panel.is_added())) {
            return;
        }
        let color = TextColor(if view.settings().shaders.enabled {
            TEXT_BRIGHT
        } else {
            TEXT_DIM
        });
        for &child in resets.iter().flatten() {
            if let Ok(mut text) = colors.get_mut(child) {
                text.set_if_neq(color);
            }
        }
    }

    /// Describes the hovered option, or says how to see a description.
    pub(in crate::settings) fn describe(
        view: SettingsView<'_>,
        rows: Query<'_, '_, (&ShaderRow, Ref<'_, Hovered>)>,
        mut lines: Query<'_, '_, &mut Text, With<ShaderDescription>>,
    ) {
        let hover_moved = rows.iter().any(|(_, hovered)| hovered.is_changed());
        // A freshly spawned line is empty and needs the hint.
        if !(hover_moved
            || view.changed()
            || lines.iter().any(|t| t.0.is_empty()))
        {
            return;
        }
        let key = rows
            .iter()
            .find(|(_, hovered)| hovered.0)
            .map_or("settings.shader.hint", |(row, _)| row.0.description());
        let shown = Text(view.text(key));
        for mut line in &mut lines {
            line.set_if_neq(shown.clone());
        }
    }
}
