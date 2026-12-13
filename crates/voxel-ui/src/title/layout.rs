//! Shared panel and button layout for the title pages.
use super::*;

impl TitleBuilder<'_, '_, '_> {
    /// The translation of `key` in the player's language.
    pub(super) fn text(&self, key: &'static str) -> &str {
        self.translations.text(self.locale, key)
    }

    /// Places the game's name above a dark framed panel titled `title`.
    pub(super) fn screen(
        &mut self,
        title: &'static str,
        width: f32,
    ) -> GlassScreen {
        let screen =
            GlassScreen::spawn(self.commands, "Title screen", title, px(width));
        let logo = self
            .commands
            .spawn((
                Text::new("VOXEL HORIZON"),
                TextFont::from_font_size(38.),
                crate::theme::TEXT_SHADOW,
                TextColor(TEXT_BRIGHT),
            ))
            .id();
        self.commands
            .entity(screen.overlay)
            .insert((
                TitleScreen,
                DespawnOnExit(GameState::Title),
                // Let the painted valley show through around the central stone panel.
                BackgroundColor(Color::srgba(0.025, 0.042, 0.075, 0.16)),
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
    pub(super) fn problem(&mut self, panel: Entity, problem: Option<&str>) {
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
    pub(super) fn buttons(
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
        // Leave space between Multiplayer and Delete even when all five actions are present.
        let min_width = if groups.iter().map(|g| g.len()).sum::<usize>() >= 5 {
            104.
        } else {
            112.
        };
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
                Skin::button_sized(self.commands, skin, key, min_width, 32.)
                    .insert((action, ChildOf(group)));
            }
        }
    }
}
