//! Directional filters are prepared on the game thread and adopted by the audio thread at block boundaries.

mod stream;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, Ordering},
};

use bevy::prelude::*;
use sofar::reader::{Filter, OpenOptions, Sofar};
use sofar::render::{
    FilterPublisher, FilterTransition, Renderer, RendererPlan,
};
use typed_builder::TypedBuilder;

use crate::playback::{PendingOutput, SoundPosition};
use crate::source::DrySound;
// Custom sinks can name the decoder while its device-side implementation stays private.
pub use stream::BinauralStream;

/// The measurement sample rate and the convolution partition size, in mono frames.
const SAMPLE_RATE: u32 = 44_100;
const BLOCK: usize = 128;

/// Optional coloration of a spatial voice before the head filter. Default is transparent.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct VoiceLowPass(f32);

impl VoiceLowPass {
    // Keep the requested pole below unity even for a zero cutoff.
    const MIN_CUTOFF_HZ: f32 = 20.;

    /// Convert a cutoff in Hz to the pole of a one-pole low-pass at the HRTF sample rate.
    #[must_use]
    pub fn from_hz(hz: f32) -> Self {
        Self(
            (-std::f32::consts::TAU * hz.max(Self::MIN_CUTOFF_HZ)
                / SAMPLE_RATE as f32)
                .exp(),
        )
    }
}

/// Independent, click-free controls shared with a single real-time decoder.
struct Acoustics {
    gain: AtomicU32,
    pole: AtomicU32,
}

/// Game-thread pose lookup and the FFT plan shared by all world emitters.
#[derive(Resource)]
pub(crate) struct HrtfProfile {
    sofa: Sofar,
    plan: RendererPlan,
    max_delay: f32,
}

impl Default for HrtfProfile {
    /// Loads the embedded measurements and shares their convolution plan across world emitters.
    fn default() -> Self {
        let sofa = OpenOptions::new()
            .sample_rate(SAMPLE_RATE as f32)
            .open_data(include_bytes!("../../data/MIT_KEMAR_normal_pinna.sofa"))
            .expect("bundled KEMAR profile must be valid");
        let plan = RendererPlan::builder(sofa.filter_len())
            .with_sample_rate(sofa.sample_rate())
            .with_partition_len(BLOCK)
            .build()
            .expect("valid KEMAR convolution dimensions");
        tracing::info!(
            "loaded KEMAR headphone profile by Bill Gardner and Keith Martin (MIT Media Lab): {} directions, {} taps at {} Hz",
            sofa.num_measurements(),
            sofa.filter_len(),
            SAMPLE_RATE
        );
        Self {
            max_delay: sofa.max_delay(),
            sofa,
            plan,
        }
    }
}

impl HrtfProfile {
    /// Samples the measured sphere in SOFA coordinates (+X front, +Y left, +Z up).
    fn filter(&self, direction: Vec3, filter: &mut Filter) {
        let direction = direction * self.sofa.lookup().radius_min;
        self.sofa
            .filter(-direction.z, -direction.x, direction.y, filter);
    }

    /// Starts each voice at its propagated pose and updates moving emitters or listeners.
    pub(crate) fn sync(
        profile: Res<'_, Self>,
        mut commands: Commands<'_, '_>,
        listeners: Query<'_, '_, &GlobalTransform, With<SpatialListener>>,
        emitters: Query<'_, '_, EmitterState<'_>>,
        mut assets: ResMut<'_, Assets<BinauralSound>>,
    ) {
        if emitters.is_empty() {
            return;
        }
        let listener = listeners.iter().next().copied().unwrap_or_default();
        let rotation = listener.rotation().inverse();
        for (id, transform, emitter, low_pass, player) in &emitters {
            let delta = transform.translation() - listener.translation();
            // Only point sources use inverse-square attenuation. Area sources
            // still derive their bearing from both propagated transforms.
            let offset = rotation
                * match emitter.position {
                    SoundPosition::Direction(v) => v.normalize_or_zero(),
                    SoundPosition::Area(_) => delta.normalize_or_zero(),
                    // Listener voices normally bypass HRTF. Preserve their
                    // original transform fallback and require new modes to opt in.
                    SoundPosition::World(_)
                    | SoundPosition::Attached(_)
                    | SoundPosition::Listener => delta,
                };
            if !offset.is_finite() {
                tracing::warn!(
                    "discarding spatial voice {id} with an invalid listener or emitter transform"
                );
                commands.entity(id).try_despawn();
                continue;
            }
            if let Some(player) = player {
                if let Some(sound) = assets.get_mut_untracked(&player.0) {
                    sound.steer(&profile, offset, *low_pass);
                }
            } else {
                let sound = BinauralSound::new(
                    &profile,
                    emitter.clone(),
                    offset,
                    *low_pass,
                );
                commands
                    .entity(id)
                    .insert((AudioPlayer(assets.add(sound)), PendingOutput));
            }
        }
    }
}

/// Original audio parameters; pitch and looping are applied before the head filter.
#[derive(Component, Clone)]
#[require(VoiceLowPass)]
pub(crate) struct SpatialEmitter {
    pub(crate) dry: DrySound,
    pub(crate) pitch: f32,
    pub(crate) position: SoundPosition,
}

/// A newly spawned voice has no player until its first valid world transform.
type EmitterState<'a> = (
    Entity,
    &'a GlobalTransform,
    &'a SpatialEmitter,
    &'a VoiceLowPass,
    Option<&'a AudioPlayer<BinauralSound>>,
);

/// Filter state touched only by game-side asset setup and transform updates.
struct Steering {
    direction: Vec3,
    filter: Filter,
    publisher: Option<FilterPublisher>,
}

/// Spatial asset for one `AudioPlayer<BinauralSound>`. Use one decoder per instance.
/// Creating a replacement decoder redirects live steering to the new stream.
#[derive(Asset, TypePath, TypedBuilder)]
// Only the mixer can construct a voice with a matching filter and convolution plan.
#[builder(builder_method(vis = "pub(self)"), builder_type(vis = "pub(self)"))]
pub struct BinauralSound {
    emitter: SpatialEmitter,
    plan: RendererPlan,
    max_delay: f32,
    controls: Arc<Acoustics>,
    steering: Mutex<Steering>,
}

impl BinauralSound {
    // Ignore rotations below half a degree and smooth larger changes across two blocks.
    const STEERING_COSINE: f32 = 0.999_961_9;
    const CROSSFADE_BLOCKS: usize = 2;

    /// Installs the first direction before Bevy can construct a decoder.
    fn new(
        profile: &HrtfProfile,
        emitter: SpatialEmitter,
        offset: Vec3,
        low_pass: VoiceLowPass,
    ) -> Self {
        let mut filter = Filter::new(profile.plan.filter_len());
        let direction = offset.normalize_or(Vec3::NEG_Z);
        profile.filter(direction, &mut filter);
        Self::builder()
            .emitter(emitter)
            .plan(profile.plan.clone())
            .max_delay(profile.max_delay)
            .controls(Arc::new(Acoustics {
                gain: AtomicU32::new(distance_gain(offset).to_bits()),
                pole: AtomicU32::new(low_pass.0.to_bits()),
            }))
            .steering(Mutex::new(Steering {
                direction,
                filter,
                publisher: None,
            }))
            .build()
    }

    /// Distance and shelter may change without rotating the head filter.
    fn steer(
        &mut self,
        profile: &HrtfProfile,
        offset: Vec3,
        low_pass: VoiceLowPass,
    ) {
        for (control, value) in [
            (&self.controls.gain, distance_gain(offset)),
            (&self.controls.pole, low_pass.0),
        ] {
            if control.load(Ordering::Relaxed) != value.to_bits() {
                control.store(value.to_bits(), Ordering::Relaxed);
            }
        }
        let direction = offset.normalize_or(Vec3::NEG_Z);
        let state = self
            .steering
            .get_mut()
            .expect("exclusive game-thread filter state");
        if direction.dot(state.direction) >= Self::STEERING_COSINE {
            return;
        }
        state.direction = direction;
        profile.filter(direction, &mut state.filter);
        if let Some(publisher) = &mut state.publisher
            && publisher.is_connected()
            && let Err(error) = publisher.publish_filter(&state.filter)
            && !matches!(error, sofar::render::Error::RendererDisconnected)
        {
            tracing::warn!("cannot update headphone filter: {error}");
        }
    }
}

/// Applies inverse-square attenuation in world units, capped at unity within one unit.
fn distance_gain(offset: Vec3) -> f32 {
    offset.length_squared().max(1.).recip()
}

impl Decodable for BinauralSound {
    type Decoder = BinauralStream;

    /// Creates the render state on Bevy's playback system before handing its receiver to the mixer.
    fn decoder(&self) -> Self::Decoder {
        let mut state = self.steering.lock().expect("game-thread filter state");
        let mut renderer = Renderer::builder(&self.plan)
            .with_max_delay(self.max_delay)
            .with_filter_transition(FilterTransition::crossfade(
                BLOCK * Self::CROSSFADE_BLOCKS,
            ))
            .build()
            .expect("valid KEMAR renderer options");
        renderer
            .set_filter(&state.filter)
            .expect("filter from the same KEMAR plan");
        let (publisher, renderer) = renderer.into_realtime();
        state.publisher = Some(publisher);
        #[expect(
            clippy::cast_sign_loss,
            reason = "renderer construction validates nonnegative delay capacity"
        )]
        let tail = self.plan.filter_len() - 1
            + (self.max_delay * SAMPLE_RATE as f32).ceil() as usize;
        BinauralStream::new(
            &self.emitter,
            renderer,
            tail,
            Arc::clone(&self.controls),
        )
    }
}
