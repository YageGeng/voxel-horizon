//! Connection progress, cancellation and the live status bar.
use super::*;

impl TitleBuilder<'_, '_, '_> {
    /// Show a cancellable launch screen as soon as the request is dispatched.
    pub(super) fn loading(
        &mut self,
        status: &ConnectionStatus,
        started: Duration,
    ) {
        let (title, target, hint) = match status {
            ConnectionStatus::World { name, seed, .. }
            | ConnectionStatus::Receiving { name, seed, .. } => (
                "title.preparing",
                format!(
                    "{} · {}",
                    name,
                    self.text("title.seed_of").replace("%s", &seed.to_string())
                ),
                "title.prepare_hint",
            ),
            ConnectionStatus::Server(addr) => {
                ("title.connecting", addr.to_string(), "title.connect_hint")
            },
        };
        let screen = self.screen(title, 520.);
        self.commands.spawn((
            Text::new(target),
            TextFont::from_font_size(16.),
            TextColor(TEXT_BRIGHT),
            ChildOf(screen.panel),
        ));
        let track = self
            .commands
            .spawn((
                Node {
                    height: px(6),
                    margin: UiRect::vertical(px(14)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(crate::theme::RAIL),
                ChildOf(screen.panel),
            ))
            .id();
        self.commands.spawn((
            LoadingBar,
            Node {
                width: percent(0),
                height: percent(100),
                ..default()
            },
            BackgroundColor(crate::theme::ACCENT),
            ChildOf(track),
        ));
        self.commands.spawn((
            LoadingLabel {
                started,
                last: None,
            },
            Text::default(),
            TextFont::from_font_size(15.),
            TextColor(TEXT),
            ChildOf(screen.panel),
        ));
        self.commands.spawn((
            LocalizedText(hint),
            TextFont::from_font_size(13.),
            TextColor(TEXT_DIM),
            Node {
                margin: UiRect::top(px(8)),
                ..default()
            },
            ChildOf(screen.panel),
        ));
        self.buttons(
            screen.panel,
            [
                &[(TitleAction::Cancel, Skin::Secondary, "title.cancel")],
                &[(TitleAction::Quit, Skin::Ghost, "title.quit")],
            ],
        );
    }
}
impl LoadingLabel {
    /// Show progress for the nearby terrain that has actually arrived.
    pub(super) fn refresh(
        status: Res<'_, ConnectionStatus>,
        time: Res<'_, Time<Real>>,
        settings: Res<'_, GameSettings>,
        translations: Res<'_, Translations>,
        mut labels: Query<'_, '_, (&mut Self, &mut Text)>,
        mut bars: Query<'_, '_, &mut Node, With<LoadingBar>>,
    ) {
        let Ok((mut label, mut text)) = labels.single_mut() else {
            return;
        };
        let elapsed = time.elapsed().saturating_sub(label.started);
        let secs = elapsed.as_secs();
        let (key, progress) = match &*status {
            // Native erosion is part of streaming, so startup needs no global simulation meter.
            ConnectionStatus::World { preparation, .. }
                if preparation.cancelled() =>
            {
                ("title.cancelling", None)
            },
            ConnectionStatus::World { .. } => ("title.starting", None),
            ConnectionStatus::Server(_) => ("title.connecting", None),
            // Receiving reflects decoded data around the player, independent of render distance.
            ConnectionStatus::Receiving { percent, .. } => {
                ("title.receiving", Some(*percent))
            },
        };
        if let Ok(mut node) = bars.single_mut() {
            let (width, left) = progress.map_or_else(
                || (22., 39. * (1. - (elapsed.as_secs_f32() * 2.).cos())),
                |p| (f32::from(p), 0.),
            );
            if node.width != percent(width) || node.left != percent(left) {
                node.width = percent(width);
                node.left = percent(left);
            }
        }
        if label.last != Some((key, progress, secs)) {
            label.last = Some((key, progress, secs));
            let message =
                translations.text(settings.locale(&translations), key);
            let pct =
                progress.map_or_else(String::new, |value| format!(" {value}%"));
            text.0 =
                format!("{message}{pct}  ·  {:02}:{:02}", secs / 60, secs % 60);
        }
    }
}
