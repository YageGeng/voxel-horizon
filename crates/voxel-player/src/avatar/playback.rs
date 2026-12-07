//! Drives the animation player: chooses the movement and action animations each frame, fades
//! between them, and lets an action take over only the body groups it drives.

use bevy::animation::graph::AnimationNodeIndex;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use typed_builder::TypedBuilder;
use voxel_assets::{Blocks, Items};

use super::motion::{HandGesture, HandSwing};
use super::rig::{AvatarAssets, AvatarRig, AvatarRoot};
use super::shape::BodyGroup;
use super::state::{AvatarInputs, AvatarState, HeldCache, HeldPose};
use crate::{
    HotbarSelection, InWater, Inventory, MoveIntent, OnGround, Player, Velocity,
};

/// Seconds a cross-fade between two animations takes.
const FADE: f32 = 0.15;

/// How one graph node plays this frame.
#[derive(Clone, Copy, Debug, PartialEq, TypedBuilder)]
pub(super) struct NodeWeight {
    /// The graph node.
    pub node: AnimationNodeIndex,
    /// Its blend weight.
    pub weight: f32,
    /// A fixed time to show, for swings, gestures and landings.
    #[builder(default)]
    pub seek: Option<f32>,
    /// Playback speed when not seeking.
    pub speed: f32,
    /// Whether it loops.
    pub repeat: bool,
}

/// Time in the air and since landing, behind the landing animation.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct AirTime {
    /// Whether the body stood on something last frame.
    grounded: bool,
    /// Seconds in the air before the latest landing, or so far while airborne.
    airborne_for: f32,
    /// Seconds since the latest landing.
    landed_ago: f32,
}

impl AirTime {
    /// Advances by `dt`; time in water never counts as air, so leaving water is a step, not a
    /// landing.
    fn track(&mut self, on_ground: bool, in_water: bool, dt: f32) {
        match (self.grounded, on_ground) {
            (true, false) => self.airborne_for = 0.,
            (false, false) => self.airborne_for += dt,
            (false, true) => self.landed_ago = 0.,
            (true, true) => self.landed_ago += dt,
        }
        if !on_ground {
            self.landed_ago = f32::MAX;
        }
        if in_water {
            self.airborne_for = 0.;
        }
        self.grounded = on_ground;
    }
}

/// The fading weights of the movement and action animations, and the air time behind the
/// landing animation. Lives on the avatar root.
#[derive(Clone, Component, Debug, Default)]
pub(super) struct LayerBlend {
    /// Movement animations by code with their weights; the chosen one fades in.
    locomotion: Vec<(&'static str, f32)>,
    /// Upper-body actions by code with their weights.
    action: Vec<(&'static str, f32)>,
    /// Time in the air and since landing.
    air: AirTime,
}

impl LayerBlend {
    /// Fades the chosen animations in and every other one out at `dt / FADE` per frame,
    /// dropping those that reach zero.
    pub(super) fn advance(&mut self, state: &AvatarState, dt: f32) {
        let step = dt / FADE;
        /// Moves `layer` toward `target` at full weight.
        fn fade(
            layer: &mut Vec<(&'static str, f32)>,
            target: Option<&'static str>,
            step: f32,
        ) {
            if let Some(code) = target
                && !layer.iter().any(|(c, _)| *c == code)
            {
                layer.push((code, 0.));
            }
            for (code, weight) in layer.iter_mut() {
                let goal = if Some(*code) == target { 1. } else { 0. };
                *weight += (goal - *weight).clamp(-step, step);
                // Rounding must not leave a fade a hair short of its goal.
                if (goal - *weight).abs() < 1e-4 {
                    *weight = goal;
                }
            }
            layer.retain(|&(code, weight)| weight > 0. || Some(code) == target);
        }
        fade(&mut self.locomotion, Some(state.locomotion), step);
        fade(&mut self.action, state.action.map(|(code, _)| code), step);
    }

    /// Every node to play with its weight. In each group, movement yields to the actions that
    /// drive that group, so a swing takes over the arms while the legs keep walking; only the
    /// chosen clips take the state's speed or fixed time.
    pub(super) fn weights(
        &self,
        rig: &AvatarRig,
        state: &AvatarState,
    ) -> Vec<NodeWeight> {
        let mut out = Vec::new();
        for group in BodyGroup::ALL {
            let taken = self
                .action
                .iter()
                .filter(|(code, _)| {
                    rig.clip(code).and_then(|c| c.node(group)).is_some()
                })
                .map(|(_, weight)| weight)
                .sum::<f32>()
                .min(1.);
            for &(code, weight) in &self.locomotion {
                let Some(clip) = rig.clip(code) else { continue };
                let Some(node) = clip.node(group) else {
                    continue;
                };
                let chosen = code == state.locomotion;
                out.push(
                    NodeWeight::builder()
                        .node(node)
                        .weight(weight * (1. - taken))
                        .seek(state.locomotion_time.filter(|_| chosen))
                        .speed(if chosen { state.locomotion_speed } else { 1. })
                        .repeat(clip.repeat)
                        .build(),
                );
            }
            for &(code, weight) in &self.action {
                let Some(clip) = rig.clip(code) else { continue };
                let Some(node) = clip.node(group) else {
                    continue;
                };
                let phase = state
                    .action
                    .filter(|(chosen, _)| *chosen == code)
                    .and_then(|(_, phase)| phase);
                out.push(
                    NodeWeight::builder()
                        .node(node)
                        .weight(weight)
                        .seek(phase.map(|p| p * clip.duration))
                        .speed(1.)
                        .repeat(clip.repeat)
                        .build(),
                );
            }
        }
        out
    }

    /// Starts, re-weighs and stops the player's nodes to match `weights`.
    pub(super) fn apply(weights: &[NodeWeight], player: &mut AnimationPlayer) {
        let stale: Vec<_> = player
            .playing_animations()
            .map(|(&node, _)| node)
            // Nodes still in the blend keep playing even at weight zero: a movement clip covered
            // by an action must stay in step with its uncovered groups.
            .filter(|node| !weights.iter().any(|w| w.node == *node))
            .collect();
        for node in stale {
            player.stop(node);
        }
        for w in weights {
            // Playing an already playing node keeps its progress.
            let active = player.play(w.node);
            active.set_weight(w.weight);
            if w.repeat {
                active.repeat();
            }
            match w.seek {
                Some(time) => {
                    active.set_speed(0.).seek_to(time);
                }
                None => {
                    active.set_speed(w.speed);
                }
            }
        }
    }
}

/// Everything the avatar's animation choice reads each frame.
#[derive(SystemParam)]
pub(super) struct PlaybackInput<'w, 's> {
    time: Res<'w, Time<Virtual>>,
    swing: Res<'w, HandSwing>,
    gesture: Res<'w, HandGesture>,
    assets: Res<'w, AvatarAssets>,
    items: Option<Res<'w, Items>>,
    blocks: Option<Res<'w, Blocks>>,
    inventory: Res<'w, Inventory>,
    selection: Res<'w, HotbarSelection>,
    held: Local<'s, HeldCache>,
    players: Query<
        'w,
        's,
        (
            &'static OnGround,
            &'static InWater,
            &'static Velocity,
            &'static MoveIntent,
        ),
        With<Player>,
    >,
    roots: Query<
        'w,
        's,
        (
            &'static ChildOf,
            &'static mut AnimationPlayer,
            &'static mut LayerBlend,
        ),
        With<AvatarRoot>,
    >,
}

impl PlaybackInput<'_, '_> {
    /// Chooses each avatar's animations and applies their weights, speeds and phases.
    pub(super) fn drive(mut input: PlaybackInput<'_, '_>) {
        let Some(rig) = &input.assets.rig else {
            return;
        };
        let now = input.time.elapsed();
        let dt = input.time.delta_secs();
        let item = input.inventory.selected(&input.selection);
        let held = match (&input.items, &input.blocks) {
            (Some(items), Some(blocks)) => input.held.pose(items, blocks, item),
            _ => HeldPose::default(),
        };
        for (parent, mut player, mut blend) in &mut input.roots {
            let Ok((ground, water, velocity, intent)) =
                input.players.get(parent.parent())
            else {
                continue;
            };
            blend.air.track(ground.0, water.0, dt);
            let inputs = AvatarInputs::builder()
                .on_ground(ground.0)
                .in_water(water.0)
                .velocity(velocity.0)
                .sprint(intent.sprint)
                .airborne_for(blend.air.airborne_for)
                .landed_ago(blend.air.landed_ago)
                .swing(input.swing.phase(now))
                .gesture(input.gesture.phase(now))
                .held(held)
                .build();
            let state = AvatarState::from(&inputs);
            blend.advance(&state, dt);
            LayerBlend::apply(&blend.weights(rig, &state), &mut player);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avatar::shape::ShapeFile;
    use crate::avatar::tests::{rig, rig_app, shipped, touching};

    /// The shipped body with idle and walk over every group and a pickaxe over the upper body.
    fn shape() -> ShapeFile {
        let mut shape = shipped();
        let all = ["LowerTorso", "UpperTorso", "UpperArmR", "UpperArmL"];
        shape.animations = vec![
            touching("idle", &all),
            touching("walk", &all),
            touching("pickaxe", &["UpperTorso", "UpperArmR", "UpperArmL"]),
        ];
        shape
    }

    /// A state playing `locomotion` with `action`.
    fn state(
        locomotion: &'static str,
        action: Option<&'static str>,
    ) -> AvatarState {
        AvatarState::builder()
            .locomotion(locomotion)
            .locomotion_speed(1.)
            .action(action.map(|a| (a, None)))
            .build()
    }

    /// The weight the blend gives `code` in `group`.
    fn weight(
        blend: &LayerBlend,
        rig: &AvatarRig,
        code: &str,
        group: BodyGroup,
    ) -> f32 {
        let node = rig.clip(code).unwrap().node(group).unwrap();
        blend
            .weights(rig, &state("idle", None))
            .iter()
            .find(|w| w.node == node)
            .map_or(0., |w| w.weight)
    }

    /// Switching from idle to walk cross-fades in 150 ms.
    #[test]
    fn crossfade_takes_150ms() {
        let app = rig_app(shape());
        let rig = rig(&app);
        let mut blend = LayerBlend::default();
        blend.advance(&state("idle", None), 1.);
        for _ in 0..3 {
            blend.advance(&state("walk", None), 0.05);
        }
        assert_eq!(weight(&blend, rig, "walk", BodyGroup::Legs), 1.);
        assert_eq!(weight(&blend, rig, "idle", BodyGroup::Legs), 0.);
    }

    /// A full-weight action replaces movement only in the groups it drives.
    #[test]
    fn action_masks_only_its_groups() {
        let app = rig_app(shape());
        let rig = rig(&app);
        let mut blend = LayerBlend::default();
        blend.advance(&state("walk", Some("pickaxe")), 1.);
        assert_eq!(weight(&blend, rig, "walk", BodyGroup::Legs), 1.);
        assert_eq!(weight(&blend, rig, "walk", BodyGroup::ArmR), 0.);
        assert_eq!(weight(&blend, rig, "pickaxe", BodyGroup::ArmR), 1.);
    }

    /// Movement nodes an action has fully covered keep playing at weight zero, so they stay in
    /// step with the legs and come back mid-cycle when the action ends.
    #[test]
    fn covered_locomotion_keeps_its_phase() {
        let app = rig_app(shape());
        let rig = rig(&app);
        let walk =
            |group: BodyGroup| rig.clip("walk").unwrap().node(group).unwrap();
        let mut player = AnimationPlayer::default();
        let mut blend = LayerBlend::default();
        blend.advance(&state("walk", None), 1.);
        LayerBlend::apply(
            &blend.weights(rig, &state("walk", None)),
            &mut player,
        );
        blend.advance(&state("walk", Some("pickaxe")), 1.);
        LayerBlend::apply(
            &blend.weights(rig, &state("walk", Some("pickaxe"))),
            &mut player,
        );
        for group in BodyGroup::ALL {
            assert!(player.is_playing_animation(walk(group)), "{group:?}");
        }
    }

    /// Climbing out of water is not a landing.
    #[test]
    fn leaving_water_does_not_land() {
        let mut air = AirTime::default();
        air.track(true, false, 0.1);
        for _ in 0..20 {
            air.track(false, true, 0.1);
        }
        air.track(true, false, 0.016);
        assert!(air.airborne_for < 0.4, "{}", air.airborne_for);
    }
}
