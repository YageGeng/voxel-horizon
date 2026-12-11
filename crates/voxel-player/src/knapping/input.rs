//! Striking with the cursor: the ray through the cursor finds the cell of the flake under
//! it, which is outlined; a left click asks to knock it off, and so does sweeping over cells
//! with the button held.

use crate::LocalPlayer;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowEvent};
use voxel_assets::KnappingRecipes;
use voxel_inventory::KnappingPattern;

use super::view::KnapCore;
use super::{KnapCell, Knapping};
use crate::PlayerCamera;

/// The longest gap, in pixels, between the points a held sweep samples along one move: well
/// under a cell on screen, so a quick flick cannot skip one.
const SWEEP_STEP: f32 = 8.;

/// The flake cell under the cursor while striking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Resource)]
pub struct KnapHover(pub Option<usize>);

/// Cursor input for the primary window shared by native and replayed pointing.
#[derive(SystemParam)]
pub(super) struct KnapPointer<'w, 's> {
    window: Query<'w, 's, (Entity, &'static Window), With<PrimaryWindow>>,
    events: MessageReader<'w, 's, WindowEvent>,
    /// The position at the end of the previous batch for this window.
    last: Local<'s, Option<(Entity, Option<Vec2>)>>,
    /// Whether the left button is held down since a press this pointer delivered.
    held: Local<'s, bool>,
}

impl KnapPointer<'_, '_> {
    /// Delivers each primary-window left press at its original position as a click, then
    /// each move while the button stays held as a sweep along the path from the previous
    /// position, and returns the final hover.
    fn read(
        &mut self,
        mut press: impl FnMut(Vec2, fn(usize) -> KnapCell),
    ) -> Option<Vec2> {
        let Ok((primary, window)) = self.window.single() else {
            self.events.clear();
            *self.last = None;
            *self.held = false;
            return None;
        };
        // Winit's window already contains this frame's final position. Start from the last
        // batch so a move following a button edge cannot retroactively redirect that press.
        let mut cursor = self
            .last
            .filter(|(entity, _)| *entity == primary)
            .map_or_else(|| window.cursor_position(), |(_, position)| position);
        for event in self.events.read() {
            match event {
                WindowEvent::CursorMoved(moved) if moved.window == primary => {
                    let to = moved.position;
                    if *self.held {
                        // Moves arrive sparsely; sample the path between them.
                        let from = cursor.unwrap_or(to);
                        let steps =
                            (from.distance(to) / SWEEP_STEP).ceil().max(1.);
                        let mut step = 0.;
                        while step < steps {
                            step += 1.;
                            press(from.lerp(to, step / steps), KnapCell::Sweep);
                        }
                    }
                    cursor = Some(to);
                },
                WindowEvent::CursorLeft(left) if left.window == primary => {
                    cursor = None;
                },
                WindowEvent::MouseButtonInput(input)
                    if input.window == primary
                        && input.button == MouseButton::Left =>
                {
                    *self.held = input.state.is_pressed();
                    if let (true, Some(at)) = (*self.held, cursor) {
                        press(at, KnapCell::Click);
                    }
                },
                _ => {},
            }
        }
        *self.last = Some((primary, cursor));
        cursor
    }
}

impl KnapCore {
    /// The cell of the flake at `core` that `ray` meets on its front face, if any; a ray from
    /// behind the flake meets none.
    #[expect(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "the row and column are whole numbers checked to lie on the grid first"
    )]
    fn cell_at(core: &GlobalTransform, ray: Ray3d) -> Option<usize> {
        let to_local = core.affine().inverse();
        let origin = to_local.transform_point3(ray.origin);
        let direction = to_local.transform_vector3(*ray.direction);
        // The front faces +Z; a ray must come from in front and head back toward it.
        if origin.z <= 0. || direction.z >= 0. {
            return None;
        }
        let hit = origin + direction * (-origin.z / direction.z);
        let col = ((hit.x + Self::HALF) / Self::CELL).floor();
        let row = ((Self::HALF - hit.y) / Self::CELL).floor();
        const SIZE: usize = KnappingPattern::SIZE;
        let grid = 0.0..SIZE as f32;
        (grid.contains(&col) && grid.contains(&row))
            .then(|| row as usize * SIZE + col as usize)
    }

    /// Finds the cell under the cursor and asks to strike it on a left click.
    pub(super) fn pick(
        state: Single<'_, '_, &Knapping, With<LocalPlayer>>,
        mut pointer: KnapPointer<'_, '_>,
        cameras: Query<'_, '_, (&Camera, &GlobalTransform), With<PlayerCamera>>,
        cores: Query<'_, '_, &GlobalTransform, With<Self>>,
        mut hover: ResMut<'_, KnapHover>,
        mut commands: Commands<'_, '_>,
    ) {
        if matches!(*state, Knapping::Idle) {
            // World interaction uses a locked cursor. Start the picker with the last
            // native sample, without scanning unrelated window events during gameplay.
            pointer.events.clear();
            *pointer.last = pointer
                .window
                .single()
                .ok()
                .map(|(id, window)| (id, window.cursor_position()));
            *pointer.held = false;
            hover.set_if_neq(KnapHover(None));
            return;
        }
        if matches!(*state, Knapping::Choosing(_)) {
            // The first striking frame can receive a press before its first move. The press
            // that picks a recipe does not go on to sweep the flake.
            pointer.read(|_, _| {});
            *pointer.held = false;
            hover.set_if_neq(KnapHover(None));
            return;
        }
        let scene = cameras
            .iter()
            .find(|(camera, _)| camera.is_active)
            .zip(cores.single().ok());
        let cell_at = |position| {
            let ((camera, eye), core) = scene?;
            Self::cell_at(core, camera.viewport_to_world(eye, position).ok()?)
        };
        let cursor = pointer.read(|at, ask| {
            if let Some(cell) = cell_at(at) {
                commands.trigger(ask(cell));
            }
        });
        hover.set_if_neq(KnapHover(cursor.and_then(cell_at)));
    }

    /// Outlines the cell under the cursor: white if it can come off, red if the recipe keeps it.
    pub(super) fn highlight(
        state: Single<'_, '_, &Knapping, With<LocalPlayer>>,
        hover: Res<'_, KnapHover>,
        recipes: Option<Res<'_, KnappingRecipes>>,
        cores: Query<'_, '_, &GlobalTransform, With<Self>>,
        mut gizmos: Gizmos<'_, '_>,
    ) {
        let (Some((_, work, recipe)), Some(cell), Ok(core)) =
            (state.work(recipes.as_deref()), hover.0, cores.single())
        else {
            return;
        };
        if work.is_removed(cell) {
            return;
        }
        let color = if recipe.pattern.keeps(cell) {
            Color::srgb(1.0, 0.3, 0.25)
        } else {
            Color::WHITE
        };
        let centre =
            core.transform_point(Self::cell_centre(cell) + Vec3::Z * 0.001);
        gizmos.rect(
            Isometry3d::new(centre, core.rotation()),
            Vec2::splat(Self::CELL * core.scale().x),
            color,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replayed moves follow the primary window's event stream without warping the desktop.
    #[test]
    fn cursor_follows_primary_window_events() {
        use bevy::input::ButtonState;
        use bevy::input::mouse::MouseButtonInput;
        use bevy::window::{CursorLeft, CursorMoved};

        let mut app = App::new();
        app.add_message::<WindowEvent>();
        let world = app.world_mut();
        let primary = world.spawn((Window::default(), PrimaryWindow)).id();
        let other = world.spawn_empty().id();
        let moved = |window, position| {
            WindowEvent::CursorMoved(CursorMoved {
                window,
                position,
                delta: None,
            })
        };
        world.write_message(moved(primary, Vec2::ONE));
        world.write_message(WindowEvent::CursorLeft(CursorLeft {
            window: primary,
        }));
        world.write_message(moved(primary, Vec2::splat(10.)));
        world.write_message(moved(other, Vec2::splat(20.)));
        let cursor =
            world.register_system(|mut pointer: KnapPointer<'_, '_>| {
                let mut presses = Vec::new();
                let hover = pointer.read(|at, _| presses.push(at));
                (hover, presses)
            });
        assert_eq!(
            world.run_system(cursor).unwrap(),
            (Some(Vec2::splat(10.)), vec![])
        );
        // Winit publishes the final window state before gameplay sees this new batch.
        world
            .get_mut::<Window>(primary)
            .unwrap()
            .set_cursor_position(None);
        for window in [other, primary] {
            world.write_message(WindowEvent::MouseButtonInput(
                MouseButtonInput {
                    button: MouseButton::Left,
                    state: ButtonState::Pressed,
                    window,
                },
            ));
        }
        world.write_message(WindowEvent::CursorLeft(CursorLeft {
            window: primary,
        }));
        assert_eq!(
            world.run_system(cursor).unwrap(),
            (None, vec![Vec2::splat(10.)])
        );
    }

    /// A long move with the button held is sampled along its path, so no cell is skipped;
    /// releasing the button stops sweeping.
    #[test]
    fn held_sweeps_sample_the_whole_path() {
        use bevy::input::ButtonState;
        use bevy::input::mouse::MouseButtonInput;
        use bevy::window::CursorMoved;

        let mut app = App::new();
        app.add_message::<WindowEvent>();
        let world = app.world_mut();
        let window = world.spawn((Window::default(), PrimaryWindow)).id();
        let moved = |position| {
            WindowEvent::CursorMoved(CursorMoved {
                window,
                position,
                delta: None,
            })
        };
        let button = |state| {
            WindowEvent::MouseButtonInput(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window,
            })
        };
        world.write_message(moved(Vec2::ZERO));
        world.write_message(button(ButtonState::Pressed));
        world.write_message(moved(Vec2::new(100., 0.)));
        world.write_message(button(ButtonState::Released));
        world.write_message(moved(Vec2::new(200., 0.)));
        let sweep =
            world.register_system(|mut pointer: KnapPointer<'_, '_>| {
                let mut swept = Vec::new();
                pointer.read(|at, ask| {
                    if matches!(ask(0), KnapCell::Sweep(_)) {
                        swept.push(at.x);
                    }
                });
                swept
            });
        let swept = world.run_system(sweep).unwrap();
        assert_eq!(swept.last(), Some(&100.), "ends where the move does");
        let gaps = std::iter::once(0.).chain(swept.iter().copied());
        assert!(
            gaps.zip(&swept).all(|(a, b)| b - a <= SWEEP_STEP),
            "{swept:?}"
        );
    }

    /// A ray from the eye side straight at a cell centre.
    fn at(cell: usize) -> Ray3d {
        let centre = KnapCore::cell_centre(cell);
        Ray3d::new(centre + Vec3::Z * 0.3, Dir3::NEG_Z)
    }

    /// Rays through the corners and the middle find their cells; rays past the edge or from
    /// behind find none.
    #[test]
    fn rays_find_their_cell() {
        let core = GlobalTransform::IDENTITY;
        for cell in [0, 9, 90, 99, 55] {
            assert_eq!(KnapCore::cell_at(&core, at(cell)), Some(cell));
        }
        let outside = Ray3d::new(Vec3::new(0.2, 0., 0.3), Dir3::NEG_Z);
        assert_eq!(KnapCore::cell_at(&core, outside), None);
        let behind = Ray3d::new(Vec3::new(0., 0., -0.3), Dir3::Z);
        assert_eq!(KnapCore::cell_at(&core, behind), None);
    }

    /// The flake's own turn and offset are taken into account.
    #[test]
    fn rays_follow_the_flake() {
        let core = GlobalTransform::from(
            Transform::from_xyz(1., 2., 3.)
                .with_rotation(Quat::from_rotation_y(0.7)),
        );
        let centre = core.transform_point(KnapCore::cell_centre(23));
        let normal = core.rotation() * Vec3::Z;
        let ray =
            Ray3d::new(centre + normal * 0.3, Dir3::new(-normal).unwrap());
        assert_eq!(KnapCore::cell_at(&core, ray), Some(23));
    }
}
