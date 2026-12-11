//! Drop-down lists for the language and font choices.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::text::FontCx;
use bevy::ui_widgets::{Button as PressButton, ScrollArea};
use voxel_assets::Translations;

use super::GameSettings;
use super::controls::SettingControl;
use super::skin::{CONTROL, Skin};
use crate::theme::{ACCENT, EDGE_STRONG, POPUP, SHADOW_BAR, TEXT};

/// Height of one entry, fixed so a scroll offset maps straight to an entry index.
const ENTRY: f32 = 26.;
/// Whole entries an open list shows before it scrolls.
const VISIBLE: usize = 8;
/// Tallest an open list grows: the visible entries and half of the next, hinting at more,
/// plus the 4-pixel padding and 1-pixel border on both edges that the height includes.
const HEIGHT: f32 = ENTRY * (VISIBLE as f32 + 0.5) + 10.;
/// Rows recycled while scrolling: the visible entries plus the two cut at the edges.
const ROWS: usize = VISIBLE + 2;

/// Lists that opened or scrolled since the rows were last labeled.
type Moved = Or<(Changed<OptionList>, Changed<ScrollPosition>)>;

/// The choices that open above a drop-down control. Only the rows in view exist and
/// scrolling relabels them, so hundreds of installed fonts open as fast as two languages.
#[derive(Component)]
pub(super) struct OptionList {
    control: SettingControl,
    /// Value and label of every choice while open; the first follows the system.
    entries: Vec<(String, String)>,
    /// Recycled rows; entry `i` is drawn by row `i % rows.len()`.
    rows: Vec<Entity>,
}

impl OptionList {
    /// Adds `control`'s hidden list to `row`. It opens upward over the rows above, so the
    /// panel keeps its size on small windows.
    pub(super) fn spawn(
        commands: &mut Commands<'_, '_>,
        row: Entity,
        control: SettingControl,
    ) {
        commands.spawn((
            Self {
                control,
                entries: Vec::new(),
                rows: Vec::new(),
            },
            ScrollArea,
            ZIndex(1),
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                // Lines up with the control inside the row's padding.
                right: px(12),
                bottom: percent(100),
                width: px(CONTROL),
                max_height: px(HEIGHT),
                flex_direction: FlexDirection::Column,
                overflow: Overflow {
                    x: OverflowAxis::Clip,
                    y: OverflowAxis::Scroll,
                },
                padding: UiRect::all(px(4)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            BackgroundColor(POPUP),
            BorderColor::all(EDGE_STRONG),
            BoxShadow::new(SHADOW_BAR, px(0), px(4), px(0), px(16)),
            ChildOf(row),
        ));
    }

    /// Shows the entries in view after the list opens or scrolls. A row is relabeled only
    /// when the entry it draws changes, so scrolling by one entry reshapes one label.
    pub(super) fn bind(
        settings: Res<'_, GameSettings>,
        lists: Query<'_, '_, (&Self, &ScrollPosition), Moved>,
        mut rows: Query<'_, '_, (&mut Choice, &mut Node, &mut Name, &Children)>,
        mut labels: Query<'_, '_, (&mut Text, &mut TextColor)>,
    ) {
        for (list, scroll) in &lists {
            let shown = list.rows.len();
            let first = usize::try_from((scroll.y / ENTRY) as i64)
                .unwrap_or(0)
                .min(list.entries.len().saturating_sub(shown));
            let current = list.control.chosen(&settings);
            for (index, (value, label)) in
                list.entries.iter().enumerate().skip(first).take(shown)
            {
                let Some(Ok((mut choice, mut node, mut name, children))) =
                    list.rows.get(index % shown).map(|&row| rows.get_mut(row))
                else {
                    continue;
                };
                if choice.entry == index {
                    continue;
                }
                choice.entry = index;
                choice.value.clone_from(value);
                node.top = px(ENTRY * index as f32);
                name.set(format!("{:?} choice {}", list.control, value));
                if let Some(Ok((mut text, mut color))) =
                    children.first().map(|&child| labels.get_mut(child))
                {
                    text.0.clone_from(label);
                    color.0 = if value == current { ACCENT } else { TEXT };
                }
            }
        }
    }
}

/// One row of an open list, drawing entry `entry`; the empty value follows the system.
#[derive(Component)]
pub(super) struct Choice {
    pub(super) control: SettingControl,
    entry: usize,
    pub(super) value: String,
}

/// The drop-down lists and the installed font families they can show.
#[derive(SystemParam)]
pub(super) struct OptionLists<'w, 's> {
    pub(super) commands: Commands<'w, 's>,
    fonts: Option<ResMut<'w, FontCx>>,
    lists: Query<
        'w,
        's,
        (
            Entity,
            &'static mut OptionList,
            &'static mut Node,
            &'static mut ScrollPosition,
        ),
    >,
}

impl OptionLists<'_, '_> {
    /// Opens `control`'s list at its top, closing any other; a second press closes it.
    /// [`OptionList::bind`] labels the rows.
    pub(super) fn toggle(
        &mut self,
        control: SettingControl,
        settings: &GameSettings,
        translations: &Translations,
    ) {
        let was_open = self.lists.iter().any(|(_, list, node, _)| {
            list.control == control && node.display != Display::None
        });
        self.close();
        if was_open {
            return;
        }
        let (system, choices): (_, Vec<(String, String)>) =
            if control == SettingControl::Language {
                (
                    "settings.language.system",
                    translations
                        .languages()
                        .map(|(code, name)| (code.to_owned(), name.to_owned()))
                        .collect(),
                )
            } else {
                (
                    "settings.font.system",
                    self.families()
                        .into_iter()
                        .map(|f| (f.clone(), f))
                        .collect(),
                )
            };
        let Some((entity, mut list, mut node, mut scroll)) = self
            .lists
            .iter_mut()
            .find(|(_, list, _, _)| list.control == control)
        else {
            return;
        };
        node.display = Display::Flex;
        *scroll = ScrollPosition::default();
        list.entries = std::iter::once((
            String::new(),
            translations
                .text(settings.locale(translations), system)
                .to_owned(),
        ))
        .chain(choices)
        .collect();
        tracing::info!(
            "{:?} list shows {} choices",
            control,
            list.entries.len()
        );
        let track = self
            .commands
            .spawn((
                Node {
                    height: px(ENTRY * list.entries.len() as f32),
                    flex_shrink: 0.,
                    ..default()
                },
                ChildOf(entity),
            ))
            .id();
        list.rows = (0..list.entries.len().min(ROWS))
            .map(|_| {
                self.commands
                    .spawn((
                        PressButton,
                        Name::default(),
                        Choice {
                            control,
                            entry: usize::MAX,
                            value: String::new(),
                        },
                        Skin::Choice,
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(0),
                            right: px(0),
                            height: px(ENTRY),
                            padding: UiRect::horizontal(px(8)),
                            align_items: AlignItems::Center,
                            border_radius: BorderRadius::all(px(3)),
                            ..default()
                        },
                        ChildOf(track),
                        children![(
                            Text::default(),
                            TextFont::from_font_size(14.),
                            TextColor(TEXT),
                            TextLayout::no_wrap(),
                            Pickable::IGNORE,
                        )],
                    ))
                    .id()
            })
            .collect();
    }

    /// Hides every open list and drops its entries and rows.
    pub(super) fn close(&mut self) {
        for (entity, mut list, mut node, _) in &mut self.lists {
            if node.display != Display::None {
                node.display = Display::None;
                list.entries = Vec::new();
                list.rows.clear();
                self.commands.entity(entity).despawn_related::<Children>();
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
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rows draw the entries in view and light the current one; scrolling relabels only the
    /// rows whose entry changed and stops at the last entry.
    #[test]
    fn rows_follow_the_scroll_and_relabel_only_new_entries() {
        let mut app = App::new();
        app.insert_resource(
            GameSettings::builder().font("Font 12".into()).build(),
        )
        .add_systems(Update, OptionList::bind);
        let world = app.world_mut();
        let rows: Vec<Entity> = (0..ROWS)
            .map(|_| {
                world
                    .spawn((
                        Choice {
                            control: SettingControl::Font,
                            entry: usize::MAX,
                            value: String::new(),
                        },
                        Node::default(),
                        Name::default(),
                        children![(Text::default(), TextColor(TEXT))],
                    ))
                    .id()
            })
            .collect();
        let list = world
            .spawn((
                OptionList {
                    control: SettingControl::Font,
                    entries: (0..30)
                        .map(|i| (format!("Font {i}"), format!("Font {i}")))
                        .collect(),
                    rows: rows.clone(),
                },
                ScrollPosition::default(),
            ))
            .id();
        // Entry, label and last relabel tick of every row, in row order.
        let shown = |app: &App| {
            rows.iter()
                .map(|&row| {
                    let label = app.world().get::<Children>(row).unwrap()[0];
                    let text =
                        app.world().entity(label).get_ref::<Text>().unwrap();
                    let color = app.world().get::<TextColor>(label).unwrap().0;
                    let choice = app.world().get::<Choice>(row).unwrap();
                    (choice.entry, text.0.clone(), color, text.last_changed())
                })
                .collect::<Vec<_>>()
        };
        app.update();
        let top = shown(&app);
        assert_eq!(
            top.iter().map(|row| row.0).collect::<Vec<_>>(),
            (0..ROWS).collect::<Vec<_>>()
        );
        app.world_mut().get_mut::<ScrollPosition>(list).unwrap().y =
            ENTRY * 5.5;
        app.update();
        let scrolled = shown(&app);
        for (row, (before, after)) in top.iter().zip(&scrolled).enumerate() {
            // Rows 0..5 now draw entries 10..15; the rest keep 5..10 untouched.
            let entry = if row < 5 { row + 10 } else { row };
            assert_eq!(after.0, entry);
            assert_eq!(after.1, format!("Font {entry}"));
            assert_eq!(after.2, if entry == 12 { ACCENT } else { TEXT });
            assert_eq!(after.3 == before.3, row >= 5, "row {row} relabeled");
        }
        let node = app.world().get::<Node>(rows[0]).unwrap();
        assert_eq!(node.top, px(ENTRY * 10.));
        app.world_mut().get_mut::<ScrollPosition>(list).unwrap().y = 1e4;
        app.update();
        let mut bottom: Vec<usize> =
            shown(&app).iter().map(|row| row.0).collect();
        bottom.sort_unstable();
        assert_eq!(bottom, (30 - ROWS..30).collect::<Vec<_>>());
    }
}
