//! Short client-side contact sounds, independent of particle rendering and server simulation.
mod gait;
mod surface;

use std::{cmp::Ordering, collections::HashSet, sync::Arc};

use bevy::{ecs::system::SystemParam, prelude::*};
use typed_builder::TypedBuilder;
use voxel_assets::Blocks;
use voxel_audio::{
    AudioPlayback, MixVoices, PlaybackError, SoundBus, SoundMix, SoundPosition,
    SoundRequest, VoiceId, VoiceVolume,
};
use voxel_block::BlockId;
use voxel_core::{GameState, ResourceLocation};
use voxel_player::{
    BlockCommitted, MovementCue, MovementSounds, Player, PlayerSet, Target,
};
use voxel_render::{CameraPose, RenderSet};
use voxel_scene::MiningDebris;

use self::{gait::Gait, surface::Materials};

// Expose the compiled lookup for clients that preview pack events without playing them.
pub use surface::Materials as MaterialSounds;

/// Resolve player movement and confirmed edits on the client audio bus.
pub struct MaterialAudioPlugin;

impl Plugin for MaterialAudioPlugin {
    /// Sample around the normal physics systems only. PostUpdate runs after both remote
    /// interpolation and avatar dispatch, giving the model first choice for this frame.
    fn build(&self, app: &mut App) {
        app.register_required_components::<Player, Gait>()
            .init_resource::<Materials>()
            .init_resource::<Impacts>()
            .add_observer(Impacts::hit)
            .add_observer(Impacts::committed)
            // The registry arrives during Loading. Do not consume its change tick
            // behind the in-game condition or the first world will have no table.
            .add_systems(
                PostUpdate,
                Materials::refresh
                    .run_if(resource_exists_and_changed::<Blocks>)
                    .before(Playback::flush),
            )
            .add_systems(
                FixedUpdate,
                (
                    Gait::before.before(PlayerSet::Physics),
                    Gait::local.after(PlayerSet::Physics),
                )
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(
                PostUpdate,
                (Gait::remote, Playback::flush)
                    .chain()
                    .after(RenderSet::Sky)
                    .after(crate::SavedSettings::apply_audio)
                    .before(MixVoices)
                    .run_if(in_state(GameState::InGame)),
            )
            .add_systems(OnExit(GameState::InGame), Impacts::clear);
    }
}

/// The originating action also identifies the owner or cell needed for deduplication.
#[derive(Clone, Copy, Debug)]
enum Cause {
    Foot {
        player: Entity,
        kind: MovementCue,
        local: bool,
    },
    Hit(IVec3),
    Break(IVec3),
    Place,
}

impl Cause {
    /// Keep confirmations and local landings above speculative hits and distant walking.
    fn priority(self) -> u8 {
        match self {
            Self::Break(_) | Self::Place => 5,
            Self::Foot {
                local: true,
                kind: MovementCue::Land,
                ..
            } => 4,
            Self::Foot { local: true, .. } => 3,
            Self::Foot {
                kind: MovementCue::Land,
                ..
            } => 2,
            Self::Hit(_) => 1,
            Self::Foot { .. } => 0,
        }
    }

    /// Select a precompiled bank entry without constructing a name in the hot path.
    fn action(self) -> &'static str {
        match self {
            Self::Foot {
                kind: MovementCue::Step,
                ..
            } => "step",
            Self::Foot {
                kind: MovementCue::Land,
                ..
            } => "land",
            Self::Hit(_) => "hit",
            Self::Break(_) => "break",
            Self::Place => "place",
        }
    }
}

#[derive(Clone, Copy, Debug, TypedBuilder)]
struct Impact {
    cause: Cause,
    state: BlockId,
    point: Vec3,
    #[builder(default = 1.)]
    gain: f32,
}

impl Impact {
    /// Compare equally important footsteps by distance, leaving edits in submission order.
    fn rank(&self, other: &Self, eye: Option<Vec3>) -> Ordering {
        let order = self.cause.priority().cmp(&other.cause.priority());
        // Only remote walkers compete by distance before the final listener pass.
        if order == Ordering::Equal
            && matches!(self.cause, Cause::Foot { .. })
            && let Some(eye) = eye
        {
            return other
                .point
                .distance_squared(eye)
                .total_cmp(&self.point.distance_squared(eye));
        }
        order
    }
}

/// One frame of pending contacts, this feature's voice handles and unavailable events.
#[derive(Default, Resource)]
struct Impacts {
    pending: Vec<Impact>,
    active: Vec<(VoiceId, Impact)>,
    missing: HashSet<Arc<ResourceLocation>>,
}

impl Impacts {
    const PER_FRAME: usize = 4;
    const MAX_ACTIVE: usize = 12;
    const RANGE: f32 = 16.;

    /// Bound even a stalled client's ACK burst. A confirmed removal supersedes
    /// that cell's speculative hit regardless of which observer ran first.
    fn push(&mut self, impact: Impact, eye: Option<Vec3>) {
        const CAPACITY: usize = 32;
        match impact.cause {
            // A slow frame can straddle several local ticks. Do not play an earlier
            // stride on top of the same player's landing when those ticks catch up.
            Cause::Foot { player, kind, .. } => {
                if let Some(foot) = self.pending.iter_mut().find(|i| {
                    matches!(i.cause, Cause::Foot { player: other, .. } if player == other)
                }) {
                    if kind == MovementCue::Land {
                        *foot = impact;
                    }
                    return;
                }
            },
            Cause::Break(cell) => self
                .pending
                .retain(|i| !matches!(i.cause, Cause::Hit(at) if at == cell)),
            Cause::Hit(cell)
                if self.pending.iter().any(
                    |i| matches!(i.cause, Cause::Break(at) if at == cell),
                ) =>
            {
                return;
            },
            _ => {},
        }
        if self.pending.len() == CAPACITY {
            // Dropping the oldest walker here could discard the nearest one
            // before the mixer gets a chance to rank this frame's contacts.
            let Some((slot, lowest)) = self
                .pending
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| a.rank(b, eye))
            else {
                return;
            };
            if impact.rank(lowest, eye) == Ordering::Less {
                return;
            }
            self.pending.remove(slot);
        }
        self.pending.push(impact);
    }

    /// Only Hit represents the mining cadence. Chips share it, and Break is visual feedback.
    fn hit(
        event: On<'_, '_, MiningDebris>,
        target: Option<Res<'_, Target>>,
        mut impacts: ResMut<'_, Self>,
    ) {
        if let MiningDebris::Hit { state, point, face } = *event {
            // The picked owner is exact even on cell boundaries and overhanging models.
            let cell = target.and_then(|t| t.0).map_or_else(
                || (point - face.normal().as_vec3() * 0.001).floor().as_ivec3(),
                |hit| hit.cell,
            );
            impacts.push(
                Impact::builder()
                    .cause(Cause::Hit(cell))
                    .state(state)
                    .point(point)
                    .build(),
                None,
            );
        }
    }

    /// Both standalone edits and matched reliable receipts supply the actual affected state.
    fn committed(
        event: On<'_, '_, BlockCommitted>,
        mut impacts: ResMut<'_, Self>,
    ) {
        let (cause, cell, state) = match *event {
            BlockCommitted::Break { cell, state } => {
                (Cause::Break(cell), cell, state)
            },
            BlockCommitted::Place { cell, state } => {
                (Cause::Place, cell, state)
            },
        };
        impacts.push(
            Impact::builder()
                .cause(cause)
                .state(state)
                .point(cell.as_vec3() + Vec3::splat(0.5))
                .build(),
            None,
        );
    }

    /// The mixer stops world voices. Reset any retained bodies too, so a new
    /// session cannot inherit a partial stride, landing or model suppression.
    fn clear(
        mut impacts: ResMut<'_, Self>,
        mut players: Query<'_, '_, (&mut Gait, &mut MovementSounds)>,
    ) {
        *impacts = Self::default();
        for (mut gait, mut movement) in &mut players {
            *gait = Gait::default();
            *movement = MovementSounds::default();
        }
    }
}

/// Use the active spatial listener for both interest changes and the final distance cutoff.
#[derive(SystemParam)]
struct Listener<'w, 's> {
    time: Res<'w, Time<Real>>,
    cameras: Query<
        'w,
        's,
        (&'static Camera, &'static CameraPose),
        With<SpatialListener>,
    >,
}

impl Listener<'_, '_> {
    /// Ignore inactive or preview cameras, even if they still have a cached pose.
    fn eye(&self) -> Option<Vec3> {
        self.cameras.iter().find_map(|(camera, pose)| {
            camera.is_active.then_some(pose.translation)
        })
    }
}

/// Share the mixer, player contacts and event table across all candidates in this frame.
#[derive(SystemParam, TypedBuilder)]
struct Playback<'w, 's> {
    audio: AudioPlayback<'w, 's>,
    mix: Res<'w, SoundMix>,
    materials: Res<'w, Materials>,
    listener: Listener<'w, 's>,
    wearers: Query<'w, 's, &'static mut MovementSounds>,
    voices: Query<'w, 's, (), With<VoiceVolume>>,
}

impl Playback<'_, '_> {
    /// Retire completed handles and consume the frame even while muted or without a listener.
    fn flush(mut playback: Playback<'_, '_>, mut impacts: ResMut<'_, Impacts>) {
        let Impacts {
            active,
            pending,
            missing,
        } = &mut *impacts;
        active.retain(|(id, _)| playback.voices.contains(id.entity()));
        if pending.is_empty() {
            return;
        }
        let Some(eye) = playback
            .listener
            .eye()
            .filter(|_| playback.mix.master > 0. && playback.mix.effects > 0.)
        else {
            pending.clear();
            return;
        };
        // Stable order preserves the order of simultaneous confirmations. Draining
        // also discards the unplayed tail when the per-frame budget is exhausted.
        pending.sort_by(|a, b| b.rank(a, Some(eye)));
        let mut started = 0;
        for impact in pending.drain(..) {
            if impact.point.distance_squared(eye) > Impacts::RANGE.powi(2) {
                continue;
            }
            // Do not evict another bus or even one of our own voices on a failed request.
            let victim = if active.len() == Impacts::MAX_ACTIVE {
                let Some((index, (_, lowest))) = active
                    .iter()
                    .enumerate()
                    .min_by(|(_, (_, a)), (_, (_, b))| a.rank(b, Some(eye)))
                else {
                    break;
                };
                if impact.rank(lowest, Some(eye)) != Ordering::Greater {
                    break;
                }
                Some(index)
            } else {
                None
            };
            if let Some(id) = playback.start(impact, missing) {
                if let Some(index) = victim {
                    playback.audio.stop(active.remove(index).0);
                }
                active.push((id, impact));
                started += 1;
                if started == Impacts::PER_FRAME {
                    break;
                }
            }
        }
    }

    /// Start a dry one-shot at the contact point. Only the spatial mixer applies rolloff.
    fn start(
        &mut self,
        impact: Impact,
        missing: &mut HashSet<Arc<ResourceLocation>>,
    ) -> Option<VoiceId> {
        let event =
            self.materials.event(impact.state, impact.cause.action())?;
        if missing.contains(event) {
            return None;
        }
        let now = self.listener.time.elapsed();
        let wearer = match impact.cause {
            Cause::Foot { player, kind, .. } => {
                let cues = self.wearers.get_mut(player).ok()?;
                if cues.recent(kind, now) {
                    return None;
                }
                Some((cues, kind))
            },
            _ => None,
        };
        let request = SoundRequest::builder()
            // Reuse the parsed namespace and path for every contact on this material.
            .source(Arc::clone(event))
            .bus(SoundBus::Effects)
            .position(SoundPosition::World(impact.point))
            .volume(impact.gain)
            .build();
        match self.audio.play(request) {
            Ok(id) => {
                if let Some((mut cues, kind)) = wearer {
                    cues.record(kind, now);
                }
                Some(id)
            },
            Err(
                PlaybackError::UnknownEvent(_) | PlaybackError::MissingClip,
            ) => {
                // The mixer already reported this event once.
                missing.insert(Arc::clone(event));
                None
            },
            Err(_) => None,
        }
    }
}
