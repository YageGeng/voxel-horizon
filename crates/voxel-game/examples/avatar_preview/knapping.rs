//! Drives the knapping previews through the same window input and ray picking as the game.

use std::time::Duration;

use bevy::diagnostic::FrameCount;
use bevy::ecs::system::SystemParam;
use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy::window::{CursorMoved, PrimaryWindow, WindowEvent};
use voxel_assets::KnappingRecipes;
use voxel_inventory::{Item, ItemStack, KnappingPattern};
use voxel_particles::MiningDebris;
use voxel_player::{
    Blow, Inventory, KnapCore, KnapHover, Knapping, LocalPlayer, PlayerCamera,
    PlayerView,
};

use super::{Act, LOOSE, PreviewCamera};

/// Frame of the last knapping request emitted by the real input path.
#[derive(Default, Resource)]
pub(super) struct ChipFrame(Option<u32>);

impl ChipFrame {
    /// Records only successful strikes so an old effect cannot satisfy the exposure check.
    pub(super) fn observe(
        event: On<'_, '_, MiningDebris>,
        frame: Res<'_, FrameCount>,
        mut last: ResMut<'_, Self>,
    ) {
        if matches!(*event, MiningDebris::Chips { .. }) {
            last.0 = Some(frame.0);
        }
    }
}

/// Writes the cursor position and the two input streams normally supplied by winit.
#[derive(SystemParam)]
pub(super) struct PreviewPointer<'w, 's> {
    pub(super) window:
        Single<'w, 's, (Entity, &'static Window), With<PrimaryWindow>>,
    buttons: MessageWriter<'w, MouseButtonInput>,
    events: MessageWriter<'w, WindowEvent>,
}

impl PreviewPointer<'_, '_> {
    /// Places the pointer in logical pixels for both the game's ray and Bevy's UI picker.
    fn point(&mut self, position: Vec2) -> Result<(), String> {
        let (entity, window) = *self.window;
        if !Rect::from_corners(Vec2::ZERO, window.size()).contains(position) {
            return Err(format!("cursor at {position} is outside the window"));
        }
        let previous = window.cursor_position();
        self.events.write(WindowEvent::CursorMoved(CursorMoved {
            window: entity,
            position,
            delta: previous.map(|from| position - from),
        }));
        Ok(())
    }

    /// Delivers a physical button edge to gameplay and to the native window event stream.
    fn button(&mut self, button: MouseButton, state: ButtonState) {
        let input = MouseButtonInput {
            button,
            state,
            window: self.window.0,
        };
        self.buttons.write(input);
        self.events.write(WindowEvent::MouseButtonInput(input));
    }
}

/// Input and observations of a running game, shared by the shots of the flake.
#[derive(SystemParam)]
pub(super) struct KnapDriver<'w, 's> {
    pub(super) pointer: PreviewPointer<'w, 's>,
    state: Single<'w, 's, &'static Knapping, With<LocalPlayer>>,
    recipes: Option<Res<'w, KnappingRecipes>>,
    hover: Res<'w, KnapHover>,
    clock: ResMut<'w, TimeUpdateStrategy>,
    nodes: Query<
        'w,
        's,
        (
            &'static Name,
            &'static UiGlobalTransform,
            &'static Visibility,
        ),
        With<Node>,
    >,
    camera: Query<
        'w,
        's,
        (&'static Camera, &'static GlobalTransform),
        With<PlayerCamera>,
    >,
    core: Query<'w, 's, &'static GlobalTransform, With<KnapCore>>,
    chips: Res<'w, ChipFrame>,
    frame: Res<'w, FrameCount>,
    orbit: Query<'w, 's, &'static Camera, With<PreviewCamera>>,
}

/// When a knapping shot strikes: the shot, the first recipe's waste cells struck in order
/// until its shape is cut free, and how many of them it knocks off.
struct Blows {
    act: Act,
    struck: u128,
    count: u32,
}

impl Blows {
    /// Schedules `act`'s blows at a flake shaped by `pattern`.
    fn new(act: Act, pattern: KnappingPattern) -> Self {
        let mut struck = 0;
        let mut left = pattern.waste();
        while !pattern.is_cut_free(struck) {
            // Strike the lowest waste cell next.
            let next = left.isolate_lowest_one();
            struck |= next;
            left ^= next;
        }
        let total = struck.count_ones();
        let count = match act {
            Act::KnapDone => total,
            Act::KnapStrike => total / 2 + 1,
            _ => total / 2,
        };
        Self { act, struck, count }
    }

    /// The frame the last blow ends on.
    fn finished(&self) -> u32 {
        KnapDriver::FIRST + self.count * KnapDriver::FRAMES_PER_BLOW
    }

    /// The capture frame: the strike shot's landing frame; the others let the final pose settle.
    fn capture(&self) -> u32 {
        if matches!(self.act, Act::KnapStrike) {
            self.finished() - 1
        } else {
            self.finished() + 6
        }
    }
}

impl KnapDriver<'_, '_> {
    /// Frame for the first right click, after the flint and view have settled.
    const OPEN: u32 = 12;
    /// Let the recipe UI and both arms settle before striking the flake.
    const FIRST: u32 = Self::OPEN + 16;
    /// Press, release during the downswing, then observe the landing before the next press.
    const FRAMES_PER_BLOW: u32 = 3;

    /// Finds a displayed, laid-out UI node by its in-game name.
    fn node(&self, name: &str) -> Option<&UiGlobalTransform> {
        self.nodes.iter().find_map(|(n, transform, visibility)| {
            (n.as_str() == name && *visibility != Visibility::Hidden)
                .then_some(transform)
        })
    }

    /// Whether the current shot has a knapping or inventory panel to dismiss.
    pub(super) fn screen_open(&self) -> bool {
        self.state.is_active() || self.node("menu.inventory").is_some()
    }

    /// Projects one cell of the actual animated flake through the active gameplay camera.
    fn aim(&mut self, cell: usize) -> Result<(), String> {
        let (camera, eye) = self.camera.single().map_err(|e| e.to_string())?;
        if !camera.is_active {
            return Err(
                "player camera is inactive while aiming at the flake".into()
            );
        }
        let core = self.core.single().map_err(|e| e.to_string())?;
        let point = core.transform_point(KnapCore::cell_centre(cell));
        let pixel = camera
            .world_to_viewport(eye, point)
            .map_err(|e| format!("cannot project cell {cell}: {e:?}"))?;
        self.pointer.point(pixel)
    }

    /// Replays a click through input, hit and recovery. Each phase observes the previous
    /// frame before the game's Update systems settle this frame's input.
    fn chip(
        &mut self,
        cell: usize,
        phase: u32,
        before: u128,
        last: bool,
    ) -> Result<(), String> {
        if last && phase == 2 && matches!(*self.state, Knapping::Idle) {
            return Ok(());
        }
        let Knapping::Striking(_, work) = **self.state else {
            return Err(format!(
                "session ended before cell {cell}, phase {phase}"
            ));
        };
        let after = before | (1 << cell);
        let accepted = match phase {
            0 => work.removed == before && work.blow.is_none(),
            1 => {
                work.removed == before
                    && matches!(work.blow, Some((_, Blow::Strike(hit))) if hit == cell)
            },
            _ => {
                work.removed == after
                    && matches!(work.blow, Some((_, Blow::Follow)))
            },
        };
        if !accepted {
            return Err(format!(
                "cell {cell} phase {phase} saw blow {:?}, removed {:x}, expected {:x} before impact",
                work.blow, work.removed, before
            ));
        }
        if phase == 0 {
            self.aim(cell)?;
            self.pointer.button(MouseButton::Left, ButtonState::Pressed);
        } else if phase == 1 {
            self.pointer
                .button(MouseButton::Left, ButtonState::Released);
        }
        Ok(())
    }

    /// Opens the real picker, strikes each requested cell in order and verifies the screen
    /// before returning the frame on which the screenshot may be taken.
    pub(super) fn drive(
        &mut self,
        act: Act,
        frame: u32,
        view: &mut PlayerView,
        inventory: &Inventory,
        flint: Item,
    ) -> Result<u32, String> {
        if matches!(act, Act::KnapHint) {
            if frame == Self::OPEN
                && (self.node("Knapping hint").is_none() || self.screen_open())
            {
                return Err("knapping hint is not visible in the world".into());
            }
            return Ok(Self::OPEN);
        }
        self.choose(act, frame, flint)?;
        if matches!(act, Act::KnapPicker) {
            return Ok(Self::OPEN + 3);
        }
        let recipe = self
            .recipes
            .as_deref()
            .and_then(|recipes| recipes.0.first())
            .ok_or("pack has no knapping recipes")?;
        let blows = Blows::new(act, recipe.pattern);
        self.strike(frame, &blows, view)?;
        if frame == blows.capture() {
            self.check_view(act, view)?;
            self.verify(act, blows.count, inventory, flint)?;
        }
        Ok(blows.capture())
    }

    /// Right-clicks the sky, checks that the picker lists every recipe the flint allows and,
    /// unless the shot is of the picker itself, presses the first recipe.
    fn choose(
        &mut self,
        act: Act,
        frame: u32,
        flint: Item,
    ) -> Result<(), String> {
        let recipes =
            self.recipes.as_deref().ok_or("missing knapping recipes")?;
        let press = match frame {
            f if f == Self::OPEN => {
                Some((MouseButton::Right, ButtonState::Pressed))
            },
            f if f == Self::OPEN + 1 => {
                Some((MouseButton::Right, ButtonState::Released))
            },
            f if f == Self::OPEN + 4 && !matches!(act, Act::KnapPicker) => {
                Some((MouseButton::Left, ButtonState::Pressed))
            },
            f if f == Self::OPEN + 5 && !matches!(act, Act::KnapPicker) => {
                Some((MouseButton::Left, ButtonState::Released))
            },
            _ => None,
        };
        if let Some((button, state)) = press {
            self.pointer.button(button, state);
        }
        if frame != Self::OPEN + 3 {
            return Ok(());
        }
        if !matches!(*self.state, Knapping::Choosing(_))
            || recipes.for_hands(flint, flint).any(|(index, _)| {
                self.node(&format!("Knapping recipe {index}")).is_none()
            })
        {
            return Err(
                "the knapping picker did not display its recipes".into()
            );
        }
        if !matches!(act, Act::KnapPicker) {
            let button = self
                .node("Knapping recipe 0")
                .ok_or("first recipe button is missing")?;
            let point =
                button.translation / self.pointer.window.1.scale_factor();
            self.pointer.point(point)?;
        }
        Ok(())
    }

    /// Plays the blows one waste cell at a time, then restores the clock; the half shot keeps
    /// the cursor on the next cell so its outline shows.
    fn strike(
        &mut self,
        frame: u32,
        blows: &Blows,
        view: &mut PlayerView,
    ) -> Result<(), String> {
        if frame == Self::FIRST - 1 {
            // Two 145 ms frames straddle impact and recovery. Rendering every intermediate
            // animation frame for every waste cell would make software-Vulkan checks very slow.
            *self.clock =
                TimeUpdateStrategy::ManualDuration(Duration::from_millis(145));
        }
        let smooth = TimeUpdateStrategy::ManualDuration(
            Duration::from_secs_f64(1. / 60.),
        );
        if (Self::FIRST..blows.finished()).contains(&frame) {
            let turn = (frame - Self::FIRST) / Self::FRAMES_PER_BLOW;
            let phase = (frame - Self::FIRST) % Self::FRAMES_PER_BLOW;
            let mut remaining = blows.struck;
            for _ in 0..turn {
                remaining &= remaining - 1;
            }
            let cell = remaining.trailing_zeros() as usize;
            let last = turn + 1 == blows.struck.count_ones();
            self.chip(cell, phase, blows.struck ^ remaining, last)?;
            if frame + 2 == blows.finished()
                && matches!(blows.act, Act::KnapStrike)
            {
                // Keep the follow-through and fresh chips on screen for the strike exposure.
                *self.clock = smooth;
            }
        } else if frame == blows.finished() {
            *self.clock = smooth;
            if matches!(blows.act, Act::KnapThird) {
                *view = PlayerView::Rear;
            }
        }
        if matches!(blows.act, Act::KnapHalf)
            && (blows.finished()..=blows.capture()).contains(&frame)
        {
            let Knapping::Striking(_, work) = **self.state else {
                return Err("half-finished flake was lost".into());
            };
            let next = (blows.struck & !work.removed).trailing_zeros() as usize;
            self.aim(next)?;
            if frame == blows.capture() && self.hover.0 != Some(next) {
                return Err(format!(
                    "expected the outline on cell {next}, cursor hit {:?}",
                    self.hover.0
                ));
            }
        }
        Ok(())
    }

    /// The rear shot must be seen through the active orbit camera, not the player's.
    fn check_view(&self, act: Act, view: &PlayerView) -> Result<(), String> {
        if !matches!(act, Act::KnapThird) {
            return Ok(());
        }
        let player = self.camera.single().map_err(|e| e.to_string())?.0;
        let orbit = self.orbit.single().map_err(|e| e.to_string())?;
        if *view != PlayerView::Rear || player.is_active || !orbit.is_active {
            return Err(
                "third-person shot does not own the active orbit camera".into(),
            );
        }
        Ok(())
    }

    /// Checks the scene contents, including hand consumption and the output stack for the final shot.
    fn verify(
        &self,
        act: Act,
        count: u32,
        inventory: &Inventory,
        flint: Item,
    ) -> Result<(), String> {
        let recipe = self
            .recipes
            .as_deref()
            .and_then(|recipes| recipes.0.first())
            .ok_or("first knapping recipe is missing")?;
        if matches!(act, Act::KnapDone) {
            if !matches!(*self.state, Knapping::Idle)
                || self.node("menu.inventory").is_none()
                || inventory.stack(LOOSE) != Some(ItemStack::new(flint, 8))
                || inventory.stack(Inventory::OFFHAND)
                    != Some(ItemStack::new(flint, 7))
                || inventory.stack(LOOSE + 1) != Some(recipe.result)
            {
                return Err(format!(
                    "expected the open inventory to contain {:?} after spending one off-hand flint",
                    recipe.result
                ));
            }
        } else {
            let Knapping::Striking(_, work) = **self.state else {
                return Err("missing striking session".into());
            };
            if work.recipe != 0
                || work.removed.count_ones() != count
                || work.removed & !recipe.pattern.waste() != 0
                || self.node("Knapping progress").is_none()
            {
                return Err(format!(
                    "expected {count} removed waste cells and visible progress, got {work:?}"
                ));
            }
            if matches!(act, Act::KnapStrike)
                && (!matches!(work.blow, Some((_, Blow::Follow)))
                    || !self
                        .chips
                        .0
                        .is_some_and(|f| self.frame.0.wrapping_sub(f) <= 1))
            {
                return Err(
                    "impact frame has no follow-through or newly spawned debris".into()
                );
            }
        }
        Ok(())
    }
}
