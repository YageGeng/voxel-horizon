//! Four retained, non-interactive rows for the local collector's ground transfers.

use super::slot::SlotIcons;
use crate::{CameraMode, InventoryMenu, Pickup};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::{collections::VecDeque, time::Duration};
use typed_builder::TypedBuilder;
use voxel_assets::{Items, Translations};
use voxel_core::GameState;
use voxel_ui::{
    GameSettings,
    theme::{ACCENT_HOVER, SHADOW_BAR, TEXT_ON_DARK, TOAST, TOAST_EDGE, popup},
};

/// Oldest update first, so a repeated item moves back to the bottom on screen.
#[derive(Component, Default)]
pub(crate) struct PickupFeed(VecDeque<(Duration, Pickup)>);

/// References to one permanent row, indexed upward from the bottom.
#[derive(Component)]
struct Row {
    index: usize,
    icon: Entity,
    label: Entity,
}

/// One unwrapped, count-first caption. Use shaped clusters so a CJK name is never split mid-glyph.
#[derive(Component)]
pub(crate) struct PickupCaption;

type Caption<'a> = (
    &'a mut Text,
    &'a bevy::text::ComputedTextBlock,
    &'a ComputedNode,
);

impl PickupCaption {
    /// Reserve one em for an ellipsis when a translated name exceeds its actual layout width.
    pub(crate) fn fit(
        mut labels: Query<
            '_,
            '_,
            Caption<'_>,
            (With<Self>, Changed<bevy::text::ComputedTextBlock>),
        >,
    ) {
        for (mut text, block, node) in &mut labels {
            let width = node.size().x;
            let Some(line) = block.buffer().get(0) else {
                continue;
            };
            if width == 0.
                || line.metrics().advance <= width + 0.5
                || text.ends_with('…')
            {
                continue;
            }
            let mut used = 15. / node.inverse_scale_factor();
            let mut end = 0;
            'name: for run in line.runs() {
                for cluster in run.clusters() {
                    used += cluster.advance();
                    if used > width {
                        break 'name;
                    }
                    end = cluster.text_range().end;
                }
            }
            let prefix = text.find(' ').unwrap_or_default();
            text.0.truncate(end.max(prefix));
            text.0.push('…');
        }
    }
}

type Plate<'a> = (
    &'a Row,
    &'a mut Node,
    &'a mut BackgroundColor,
    &'a mut BorderColor,
    &'a mut BoxShadow,
);

/// The live inventory preview sources and retained widgets needed to paint the feed.
#[derive(SystemParam, TypedBuilder)]
pub(crate) struct PickupRows<'w, 's> {
    icons: SlotIcons<'w>,
    #[builder(default)]
    items: Option<Res<'w, Items>>,
    translations: Res<'w, Translations>,
    settings: Res<'w, GameSettings>,
    // Keep only the two preferences that can change the shaped caption.
    text_style: Local<'s, (String, String)>,
    plates: Query<'w, 's, Plate<'static>>,
    images: Query<'w, 's, &'static mut ImageNode>,
    labels: Query<'w, 's, (&'static mut Text, &'static mut TextColor)>,
}

impl PickupFeed {
    const ROWS: usize = 4;
    const MERGE: Duration = Duration::from_millis(800);
    const HOLD: Duration = Duration::from_millis(2200);
    const FADE: Duration = Duration::from_millis(600);
    const LIFETIME: Duration = Duration::from_millis(2800);

    /// Anchor the newest row above the hotbar and allocate its siblings once per world.
    pub(super) fn spawn(commands: &mut Commands<'_, '_>) {
        let root = commands
            .spawn((
                Self::default(),
                Name::new("Pickup receipts"),
                DespawnOnExit(GameState::InGame),
                Pickable::IGNORE,
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    bottom: px(112),
                    right: px(18),
                    width: Val::Vw(35.),
                    max_width: px(300),
                    flex_direction: FlexDirection::ColumnReverse,
                    align_items: AlignItems::End,
                    row_gap: px(4),
                    ..default()
                },
            ))
            .id();
        for index in 0..Self::ROWS {
            let icon = commands
                .spawn((
                    Name::new("Pickup icon"),
                    Pickable::IGNORE,
                    ImageNode::default(),
                    Node {
                        width: px(24),
                        height: px(24),
                        flex_shrink: 0.,
                        ..default()
                    },
                ))
                .id();
            let label = commands
                .spawn((
                    Name::new("Pickup text"),
                    PickupCaption,
                    Pickable::IGNORE,
                    Text::default(),
                    TextColor(TEXT_ON_DARK),
                    TextFont::from_font_size(15.),
                    TextLayout::no_wrap(),
                    // The localized count comes first so only the end of a long name is clipped.
                    Node {
                        min_width: px(0),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                ))
                .id();
            commands
                .spawn((
                    Row { index, icon, label },
                    Pickable::IGNORE,
                    Node {
                        display: Display::None,
                        max_width: percent(100),
                        height: px(32),
                        align_items: AlignItems::Center,
                        column_gap: px(7),
                        padding: UiRect::axes(px(8), px(2)),
                        border: UiRect {
                            left: px(3),
                            ..UiRect::all(px(1))
                        },
                        border_radius: BorderRadius::all(px(3)),
                        ..default()
                    },
                    popup(),
                    ChildOf(root),
                ))
                .add_children(&[icon, label]);
        }
    }

    /// Combine only recent equal components. An older row of the same item can still be fading.
    fn push(&mut self, now: Duration, mut pickup: Pickup) {
        if let Some(index) = self.0.iter().rposition(|(last, old)| {
            now.saturating_sub(*last) <= Self::MERGE && old.same_kind(&pickup)
        }) && let Some((_, old)) = self.0.remove(index)
        {
            pickup.count += old.count;
        }
        if self.0.len() == Self::ROWS {
            self.0.pop_front();
        }
        self.0.push_back((now, pickup));
    }

    /// Keep time running behind menus and spectator cameras without replaying expired rows.
    pub(crate) fn update(
        time: Res<'_, Time<Real>>,
        mode: Res<'_, CameraMode>,
        menu: Res<'_, InventoryMenu>,
        mut messages: MessageReader<'_, '_, Pickup>,
        root: Single<
            '_,
            '_,
            (&mut Self, &mut Visibility, Ref<'_, ComputedNode>),
        >,
        mut rows: PickupRows<'_, '_>,
    ) {
        let (mut feed, mut visibility, bounds) = root.into_inner();
        if feed.0.is_empty() && messages.is_empty() {
            return;
        }
        let now = time.elapsed();
        // A wider viewport can restore the full caption without extending its lifetime.
        let mut redraw = !messages.is_empty() || bounds.is_changed();
        while feed
            .0
            .front()
            .is_some_and(|(at, _)| now.saturating_sub(*at) >= Self::LIFETIME)
        {
            feed.0.pop_front();
            redraw = true;
        }
        for &pickup in messages.read() {
            feed.push(now, pickup);
        }
        visibility.set_if_neq(
            if feed.0.is_empty()
                || menu.is_open()
                || *mode != CameraMode::Player
            {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            },
        );
        rows.paint(&feed, now, redraw);
    }
}

impl PickupRows<'_, '_> {
    /// Reuse slot previews and rebuild localized captions only when their inputs change.
    fn paint(&mut self, feed: &PickupFeed, now: Duration, redraw: bool) {
        // A volume drag changes GameSettings every frame without affecting these rows.
        let (language, font) = &mut *self.text_style;
        let restyle = (redraw || self.settings.is_changed())
            && (*language != self.settings.language
                || *font != self.settings.font);
        if restyle {
            language.clone_from(&self.settings.language);
            font.clone_from(&self.settings.font);
        }
        let items_changed = self.items.as_ref().is_some_and(Res::is_changed);
        let refresh_icons = redraw || self.icons.changed() || items_changed;
        let refresh_text = redraw
            || restyle
            || self.translations.is_changed()
            || items_changed;
        for (row, mut node, mut background, mut border, mut shadow) in
            &mut self.plates
        {
            let Some(&(at, pickup)) = feed.0.iter().rev().nth(row.index) else {
                if node.display != Display::None {
                    node.display = Display::None;
                }
                continue;
            };
            let age = now.saturating_sub(at);
            if !refresh_icons && !refresh_text && age <= PickupFeed::HOLD {
                continue;
            }
            let alpha = 1.
                - age.saturating_sub(PickupFeed::HOLD).as_secs_f32()
                    / PickupFeed::FADE.as_secs_f32();
            if node.display != Display::Flex {
                node.display = Display::Flex;
            }
            background.0 = TOAST.with_alpha(TOAST.alpha() * alpha);
            *border = BorderColor {
                left: ACCENT_HOVER.with_alpha(alpha),
                ..BorderColor::all(TOAST_EDGE.with_alpha(alpha))
            };
            for layer in &mut shadow.0 {
                layer.color = SHADOW_BAR.with_alpha(SHADOW_BAR.alpha() * alpha);
            }
            if let Ok(mut image) = self.images.get_mut(row.icon) {
                if refresh_icons {
                    let handle = self.icons.get(pickup.item);
                    image.color = if handle.is_some() {
                        Color::WHITE
                    } else {
                        Color::NONE
                    };
                    image.image = handle.unwrap_or_default();
                }
                // Missing icons keep a transparent placeholder, including throughout the fade.
                if image.color != Color::NONE {
                    image.color = Color::WHITE.with_alpha(alpha);
                }
            }
            if let Ok((mut text, mut color)) = self.labels.get_mut(row.label) {
                color.0 = TEXT_ON_DARK.with_alpha(alpha);
                if refresh_text {
                    let locale = self.settings.locale(&self.translations);
                    let name = self
                        .items
                        .as_deref()
                        .and_then(|items| {
                            self.translations.name_of(
                                locale,
                                items,
                                pickup.item,
                            )
                        })
                        .unwrap_or_else(|| pickup.item.id().to_string());
                    let caption = self
                        .translations
                        .get(locale, "hud.pickup")
                        .unwrap_or("+%s %s")
                        .replacen("%s", &pickup.count.to_string(), 1)
                        .replacen("%s", &name, 1);
                    text.set_if_neq(Text(caption));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_inventory::{Item, ItemStack};

    /// Repeated updates reorder rows, respect the exact window and never merge unlike wear.
    #[test]
    fn pickup_window_and_eviction_preserve_component_identity() {
        let mut feed = PickupFeed::default();
        let stack = ItemStack::new(
            Item::new(1, 1).with_max_damage(std::num::NonZeroU16::new(20)),
            1,
        );
        let worn = |damage| Pickup::from((stack.worn(damage).unwrap(), 1));
        feed.push(Duration::ZERO, worn(0));
        feed.push(Duration::ZERO, worn(1));
        feed.push(Duration::from_millis(800), worn(0));
        assert_eq!(feed.0.front().unwrap().1, worn(1));
        assert_eq!(feed.0.back().unwrap().1.count, 2);
        feed.push(Duration::from_millis(1601), worn(0));
        assert_eq!(feed.0.len(), 3);
        for damage in [2, 3] {
            feed.push(Duration::from_millis(1601), worn(damage));
        }
        assert_eq!(feed.0.len(), 4);
        assert_eq!(feed.0.front().unwrap().1.count, 2);
        assert_eq!(feed.0.back().unwrap().1, worn(3));
    }
}
