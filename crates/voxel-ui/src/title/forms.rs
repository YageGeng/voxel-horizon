//! World creation, multiplayer and confirmation dialogs.
use super::*;

impl TitleBuilder<'_, '_, '_> {
    /// Show the rollback boundary and keep the destructive choice separate from retry.
    pub(super) fn save_failure(&mut self, failure: &UnsavedProgress) {
        let screen = self.screen("title.save_failed", 550.);
        let rollback = match failure.last_generation {
            Some(generation) => self
                .text("title.last_checkpoint")
                .replace("%s", &generation.to_string()),
            None => self.text("title.no_checkpoint").to_owned(),
        };
        self.commands.spawn((
            Text::new(rollback),
            TextFont::from_font_size(16.),
            TextColor(TEXT_BRIGHT),
            ChildOf(screen.panel),
        ));
        self.problem(screen.panel, Some(&failure.reason));
        self.buttons(
            screen.panel,
            [
                &[(
                    TitleAction::ResolveSave(SaveDecision::Retry),
                    Skin::Primary,
                    "title.retry_save",
                )],
                &[(
                    TitleAction::ResolveSave(SaveDecision::Discard),
                    Skin::Danger,
                    "title.discard_save",
                )],
            ],
        );
    }

    /// A labelled text field on `panel` holding `value`, with an optional hint below.
    fn field(
        &mut self,
        panel: Entity,
        field: FormField,
        (label, hint): (&'static str, Option<&'static str>),
        value: &str,
    ) {
        self.commands.spawn((
            LocalizedText(label),
            TextFont::from_font_size(13.),
            TextColor(TEXT),
            Node {
                margin: UiRect::new(px(0), px(0), px(10), px(4)),
                ..default()
            },
            ChildOf(panel),
        ));
        let mut input = self.commands.spawn((
            field,
            TextInput,
            EditableText {
                // Vanilla limit on world names.
                max_characters: Some(if field == FormField::Address {
                    64
                } else {
                    32
                }),
                ..EditableText::new(value)
            },
            TextLayout::no_wrap(),
            TextFont::from_font_size(16.),
            TextColor(TEXT_BRIGHT),
            TextCursorStyle {
                color: TEXT_BRIGHT,
                ..default()
            },
            Skin::Field,
            Node {
                width: percent(100),
                padding: UiRect::axes(px(10), px(6)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(2)),
                ..default()
            },
            ChildOf(panel),
        ));
        if field == FormField::Name {
            input.insert(AutoFocus);
        }
        if let Some(hint) = hint {
            self.commands.spawn((
                LocalizedText(hint),
                TextFont::from_font_size(12.),
                TextColor(TEXT_DIM),
                Node {
                    margin: UiRect::top(px(4)),
                    ..default()
                },
                ChildOf(panel),
            ));
        }
    }

    /// Shows the endpoint and player name used for direct multiplayer connections.
    pub(super) fn join(
        &mut self,
        addr: &str,
        name: &str,
        problem: Option<&str>,
    ) {
        let screen = self.screen("title.multiplayer", 520.);
        self.field(
            screen.panel,
            FormField::Address,
            ("title.address", None),
            addr,
        );
        self.field(
            screen.panel,
            FormField::Name,
            ("title.player_name", None),
            name,
        );
        self.problem(screen.panel, problem);
        self.buttons(
            screen.panel,
            [
                &[],
                &[
                    (TitleAction::Back, Skin::Ghost, "title.back"),
                    (TitleAction::Connect, Skin::Primary, "title.connect"),
                ],
            ],
        );
    }

    /// The new world form: its name and seed.
    pub(super) fn create(
        &mut self,
        name: &str,
        seed: &str,
        problem: Option<&str>,
    ) {
        let screen = self.screen("title.new", 520.);
        self.field(screen.panel, FormField::Name, ("title.name", None), name);
        self.field(
            screen.panel,
            FormField::Seed,
            ("title.seed", Some("title.seed_hint")),
            seed,
        );
        self.problem(screen.panel, problem);
        self.buttons(
            screen.panel,
            [
                &[],
                &[
                    (TitleAction::Back, Skin::Ghost, "title.cancel"),
                    (TitleAction::Create, Skin::Primary, "title.create"),
                ],
            ],
        );
    }

    /// Asks whether to delete the world called `name`.
    pub(super) fn delete(&mut self, name: &str) {
        let screen = self.screen("title.delete_world", 500.);
        let warning = self.text("title.delete_warning").replace("%s", name);
        self.commands.spawn((
            LocalizedText("title.delete_question"),
            TextFont::from_font_size(16.),
            TextColor(TEXT_BRIGHT),
            Node {
                margin: UiRect::vertical(px(8)),
                ..default()
            },
            ChildOf(screen.panel),
        ));
        self.commands.spawn((
            Text::new(warning),
            TextFont::from_font_size(13.),
            TextColor(TEXT_DIM),
            ChildOf(screen.panel),
        ));
        self.buttons(
            screen.panel,
            [
                &[],
                &[
                    (TitleAction::Back, Skin::Secondary, "title.cancel"),
                    (TitleAction::ConfirmDelete, Skin::Danger, "title.delete"),
                ],
            ],
        );
    }
}
