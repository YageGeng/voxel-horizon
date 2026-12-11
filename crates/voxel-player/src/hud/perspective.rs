//! Camera switching feedback.
use std::time::Duration;

use bevy::prelude::*;
use voxel_assets::GameState;

use crate::settings::LocalizedText;
use crate::theme::popup;
use crate::{CameraMode, PlayerSet, PlayerView, menu::InventoryMenu};

/// Shows which camera took over after the gameplay camera is resolved.
pub(crate) struct PerspectiveHud;

impl Plugin for PerspectiveHud {
    /// Spawns the hidden label on entry and refreshes it after gameplay input.
    fn build(&self, app: &mut App) {
        app.add_systems(OnEnter(GameState::InGame), ViewNotice::spawn)
            .add_systems(
                Update,
                ViewNotice::update
                    .after(PlayerSet::Interact)
                    .run_if(in_state(GameState::InGame)),
            );
    }
}

/// Expiry of the short camera-mode label, independent of frame rate.
#[derive(Component, Default)]
struct ViewNotice(Option<Duration>);

impl ViewNotice {
    /// Resolves the visible camera so changing a remembered, inactive mode does not show a hint.
    fn label(mode: CameraMode, view: PlayerView) -> LocalizedText {
        LocalizedText(match (mode, view) {
            (CameraMode::Spectator, _) => "view.spectator",
            (_, PlayerView::First) => "view.first_person",
            (_, PlayerView::Rear) => "view.rear",
            (_, PlayerView::Front) => "view.front",
        })
    }

    /// Allocates a single unobtrusive notice above the playfield, initially hidden.
    fn spawn(
        mut commands: Commands<'_, '_>,
        mode: Res<'_, CameraMode>,
        view: Res<'_, PlayerView>,
    ) {
        commands.spawn((
            DespawnOnExit(GameState::InGame),
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                top: px(14),
                width: percent(100),
                justify_content: JustifyContent::Center,
                ..default()
            },
            children![(
                Self::default(),
                Name::new("Camera perspective"),
                Visibility::Hidden,
                Pickable::IGNORE,
                Self::label(*mode, *view),
                TextFont::from_font_size(15.),
                Node {
                    padding: UiRect::axes(px(10), px(5)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(6)),
                    ..default()
                },
                popup(),
            )],
        ));
    }

    /// Restarts the hint on an effective mode change and dismisses it on timeout or inventory focus.
    fn update(
        mode: Res<'_, CameraMode>,
        view: Res<'_, PlayerView>,
        menu: Res<'_, InventoryMenu>,
        time: Res<'_, Time<Virtual>>,
        notice: Single<
            '_,
            '_,
            (&mut Self, &mut LocalizedText, &mut Visibility),
        >,
    ) {
        let (mut notice, mut text, mut visibility) = notice.into_inner();
        if mode.is_changed() || view.is_changed() {
            let label = Self::label(*mode, *view);
            if *text != label {
                *text = label;
                if !menu.is_open() {
                    notice.0 =
                        Some(time.elapsed() + Duration::from_millis(1600));
                    visibility.set_if_neq(Visibility::Inherited);
                }
            }
        }
        if notice
            .0
            .is_some_and(|end| time.elapsed() >= end || menu.is_open())
        {
            notice.0 = None;
            visibility.set_if_neq(Visibility::Hidden);
        }
    }
}
