//! Camera switching feedback and the shoulder view's eye-ray crosshair.
use std::time::Duration;

use bevy::{prelude::*, ui::UiSystems};
use voxel_assets::GameState;

use super::InventoryHud;
use crate::{
    CameraMode, PlayerSet, PlayerView, ShoulderSide, camera::AimProjection,
    menu::InventoryMenu,
};

/// Updates the world HUD after the gameplay camera and selection are resolved.
pub(crate) struct PerspectiveHud;

impl Plugin for PerspectiveHud {
    /// Projects the current frame's selected point before the UI consumes its transform.
    fn build(&self, app: &mut App) {
        app.add_systems(OnEnter(GameState::InGame), ViewNotice::spawn)
            .add_systems(
                Update,
                ViewNotice::update
                    .after(PlayerSet::Interact)
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                PostUpdate,
                InventoryHud::project_crosshair
                    .after(AimProjection::update)
                    .before(UiSystems::Layout)
                    .run_if(in_state(GameState::InGame)),
            );
    }
}

impl InventoryHud {
    pub(super) const CROSSHAIR_COLOR: Color = Color::srgba(1., 1., 1., 0.85);

    /// Shows an amber diagonal cross only when another block obscures the selected target.
    fn project_crosshair(
        aim: Res<'_, AimProjection>,
        reticle: Single<'_, '_, (&mut UiTransform, &Children), With<Self>>,
        mut strokes: Query<'_, '_, &mut BackgroundColor>,
    ) {
        let (mut transform, children) = reticle.into_inner();
        if !aim.is_changed() && !transform.is_added() {
            return;
        }
        let (point, rotation) = match *aim {
            AimProjection::Obstructed(point) => (point, Rot2::FRAC_PI_4),
            AimProjection::Visible(point) => (point, Rot2::IDENTITY),
            _ => (Vec2::ZERO, Rot2::IDENTITY),
        };
        if rotation != transform.rotation {
            let color = if rotation == Rot2::IDENTITY {
                Self::CROSSHAIR_COLOR
            } else {
                Color::srgb_u8(255, 155, 45)
            };
            for child in children {
                if let Ok(mut stroke) = strokes.get_mut(*child) {
                    stroke.set_if_neq(BackgroundColor(color));
                }
            }
        }
        // Viewport-relative units preserve the projection under DPI and UI scale changes.
        transform.set_if_neq(UiTransform {
            rotation,
            ..UiTransform::from_xy(
                Val::Vw(50. * point.x),
                Val::Vh(-50. * point.y),
            )
        });
    }
}

/// Expiry of the short camera-mode label, independent of frame rate.
#[derive(Component, Default)]
struct ViewNotice(Option<Duration>);

impl ViewNotice {
    /// Resolves the visible camera so changing a remembered, inactive mode does not show a hint.
    fn label(
        mode: CameraMode,
        view: PlayerView,
        side: ShoulderSide,
    ) -> &'static str {
        match (mode, view, side) {
            (CameraMode::Spectator, _, _) => "Spectator",
            (_, PlayerView::First, _) => "First person",
            (_, PlayerView::Rear, _) => "Rear view",
            (_, PlayerView::Shoulder, ShoulderSide::Right) => {
                "Right shoulder  |  U to swap"
            }
            (_, PlayerView::Shoulder, ShoulderSide::Left) => {
                "Left shoulder  |  U to swap"
            }
        }
    }

    /// Allocates a single unobtrusive notice above the playfield, initially hidden.
    fn spawn(
        mut commands: Commands<'_, '_>,
        mode: Res<'_, CameraMode>,
        view: Res<'_, PlayerView>,
        side: Res<'_, ShoulderSide>,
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
                Text::new(Self::label(*mode, *view, *side)),
                TextFont::from_font_size(17.),
                TextShadow::default(),
                Node {
                    padding: UiRect::axes(px(10), px(4)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.06, 0.07, 0.08, 0.78)),
            )],
        ));
    }

    /// Restarts the hint on an effective mode change and dismisses it on timeout or inventory focus.
    fn update(
        mode: Res<'_, CameraMode>,
        view: Res<'_, PlayerView>,
        side: Res<'_, ShoulderSide>,
        menu: Res<'_, InventoryMenu>,
        time: Res<'_, Time<Virtual>>,
        notice: Single<'_, '_, (&mut Self, &mut Text, &mut Visibility)>,
    ) {
        let (mut notice, mut text, mut visibility) = notice.into_inner();
        if mode.is_changed() || view.is_changed() || side.is_changed() {
            let label = Self::label(*mode, *view, *side);
            if text.as_str() != label {
                label.clone_into(&mut text.0);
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
