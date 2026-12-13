//! Saved world rows, selection indicators and scroll handling.
use super::*;

impl WorldList {
    /// Scrolls the list under the mouse wheel.
    pub(super) fn scroll(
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
    pub(super) fn worlds(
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
                    border_radius: BorderRadius::all(px(2)),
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
}
