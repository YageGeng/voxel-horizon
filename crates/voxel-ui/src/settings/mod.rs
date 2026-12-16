//! Player preferences and the interface text they shape: language, font, field of view and
//! shader options, plus the local audio mix.

mod controls;
mod options;
mod panel;
mod shaders;
mod skin;

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::sync::LazyLock;
use std::time::Duration;

use bevy::prelude::*;
use bevy::settings::{ReflectSettingsGroup, SettingsGroup};
use bevy::text::{FontSource, GenericFontFamily};
use bevy::ui_widgets::SliderValue;
use typed_builder::TypedBuilder;
use voxel_assets::Translations;
use voxel_render::AutoProfile;

pub use controls::CycleClick;
pub use panel::SettingsPanel;
pub use shaders::ShaderPanel;
pub use shaders::{ShaderPreset, ShaderSettings};
pub use skin::Skin;

/// Player preferences. The game executable loads and saves them in `settings.toml`;
/// examples and tests keep the defaults in memory.
#[derive(
    Clone, Debug, PartialEq, Reflect, Resource, SettingsGroup, TypedBuilder,
)]
#[reflect(Resource, SettingsGroup, Default)]
#[settings_group(group = "game")]
pub struct GameSettings {
    /// Vertical field of view in degrees.
    #[builder(default = 45.)]
    pub fov: f32,
    /// Waits for the display refresh before presenting a frame.
    #[builder(default = true)]
    pub vsync: bool,
    /// Frame rate cap; zero means unlimited.
    #[builder(default)]
    pub max_fps: u32,
    /// Horizontal radius of streamed terrain, in chunks.
    #[builder(default = 12)]
    pub render_distance: i32,
    /// Shader preset and options.
    #[builder(default)]
    pub shaders: ShaderSettings,
    /// Linear levels stay independent of mute so toggling it never loses a setting.
    #[builder(default)]
    pub audio: AudioSettings,
    /// Locale code such as `zh_cn`; a code the content pack does not offer follows the system.
    #[builder(default)]
    pub language: String,
    /// Installed font family for interface text; empty uses the system UI font.
    #[builder(default)]
    pub font: String,
    /// The player model and its options.
    #[builder(default)]
    pub avatar: AvatarSettings,
}

/// Local preferences stored under `[game.audio]`, also usable without an audio backend.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, TypedBuilder)]
#[reflect(Default)]
pub struct AudioSettings {
    #[builder(default = 1.)]
    pub master: f32,
    #[builder(default = 1.)]
    pub ambient: f32,
    #[builder(default = 1.)]
    pub effects: f32,
    #[builder(default = 1.)]
    pub music: f32,
    #[builder(default)]
    pub muted: bool,
}

impl Default for AudioSettings {
    /// Keep the original unity gain when older files omit any or all channels.
    fn default() -> Self {
        Self::builder().build()
    }
}

/// The player model saved under `[game.avatar]`. Field names are part of the file format.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(Default)]
pub struct AvatarSettings {
    /// The model's id: its path below the model folder, or `default` for the built-in one.
    pub model: String,
    /// The texture's name (file stem); empty means the model's default texture.
    pub texture: String,
    /// Config-form values by model id, then variable name (such as `v.size`).
    pub configs: BTreeMap<String, BTreeMap<String, f32>>,
}

impl Default for AvatarSettings {
    /// The built-in model with its default texture and options.
    fn default() -> Self {
        Self {
            model: AvatarSettings::BUILTIN.to_owned(),
            texture: String::new(),
            configs: BTreeMap::new(),
        }
    }
}

impl AvatarSettings {
    /// The built-in model's id.
    pub const BUILTIN: &str = "default";
}

impl Default for GameSettings {
    /// A 45° lens, vsync, no frame cap, a 12-chunk view, the automatic shader preset, the system
    /// language and font.
    fn default() -> Self {
        Self::builder().build()
    }
}

impl GameSettings {
    /// Field-of-view range in degrees offered by the menu.
    pub const FOV: RangeInclusive<f32> = 30.0..=110.0;
    /// Frame caps offered by the menu besides unlimited.
    pub const MAX_FPS: RangeInclusive<u32> = 30..=250;
    /// Render distances in chunks offered by the menu.
    pub const RENDER_DISTANCE: RangeInclusive<i32> = 4..=16;

    /// Brings hand-edited values back into the ranges the menu offers.
    pub fn repair(&mut self) {
        if !Self::FOV.contains(&self.fov) {
            let fov = if self.fov.is_nan() {
                Self::default().fov
            } else {
                self.fov.clamp(*Self::FOV.start(), *Self::FOV.end())
            };
            tracing::warn!(
                "settings: field of view {} is out of range, using {}",
                self.fov,
                fov
            );
            self.fov = fov;
        }
        if self.max_fps != 0 && !Self::MAX_FPS.contains(&self.max_fps) {
            let cap = self
                .max_fps
                .clamp(*Self::MAX_FPS.start(), *Self::MAX_FPS.end());
            tracing::warn!(
                "settings: frame cap {} is out of range, using {}",
                self.max_fps,
                cap
            );
            self.max_fps = cap;
        }
        if !Self::RENDER_DISTANCE.contains(&self.render_distance) {
            let chunks = self.render_distance.clamp(
                *Self::RENDER_DISTANCE.start(),
                *Self::RENDER_DISTANCE.end(),
            );
            tracing::warn!(
                "settings: render distance {} is out of range, using {}",
                self.render_distance,
                chunks
            );
            self.render_distance = chunks;
        }
        // Options are only read back while custom; a fixed preset overwrites them anyway.
        self.shaders.options.repair();
        // Match the mixer's non-finite fallback while preserving hand-edited fractions.
        let audio = &mut self.audio;
        for gain in [
            &mut audio.master,
            &mut audio.ambient,
            &mut audio.effects,
            &mut audio.music,
        ] {
            *gain = if gain.is_finite() {
                gain.clamp(0., 1.)
            } else {
                0.
            };
        }
    }

    /// Shortest time between frames, or `None` without a cap.
    #[must_use]
    pub fn frame_budget(&self) -> Option<Duration> {
        (self.max_fps > 0)
            .then(|| Duration::from_secs_f64(1. / f64::from(self.max_fps)))
    }

    /// Locale of displayed text: the chosen language when the pack offers it, else the
    /// offered one closest to the system's.
    #[must_use]
    pub fn locale<'a>(&'a self, translations: &'a Translations) -> &'a str {
        if translations.offers(&self.language) {
            &self.language
        } else {
            translations.closest(Self::system_locale())
        }
    }

    /// Locale code the desktop asks for, such as `ja_jp` for `ja_JP.UTF-8`, read once.
    ///
    /// shortcut: reads only the POSIX `LC_ALL`, `LC_MESSAGES` and `LANG` variables, so
    /// Windows and macOS start in English until the player picks a language; query the
    /// platform locale APIs once those builds ship.
    fn system_locale() -> &'static str {
        static LOCALE: LazyLock<String> = LazyLock::new(|| {
            let lang = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(
                |name| std::env::var(name).ok().filter(|v| !v.is_empty()),
            );
            // Drop the encoding and modifier: `zh_CN.UTF-8@pinyin` asks for `zh_cn`.
            let locale = lang
                .as_deref()
                .and_then(|l| l.split(['.', '@']).next())
                .unwrap_or(Translations::FALLBACK)
                .to_ascii_lowercase();
            tracing::info!(
                "system language {:?} asks for locale {}",
                lang,
                locale
            );
            locale
        });
        LOCALE.as_str()
    }

    /// Font for interface text: the chosen family, with the system UI font for missing glyphs.
    #[must_use]
    pub fn font_source(&self) -> FontSource {
        let system = FontSource::Generic(GenericFontFamily::SystemUi);
        if self.font.is_empty() {
            system
        } else {
            FontSource::list([FontSource::family(self.font.as_str()), system])
        }
    }

    /// Gives newly inserted text the chosen font.
    fn adopt_font(
        insert: On<'_, '_, Insert<TextFont>>,
        settings: Res<'_, Self>,
        mut fonts: Query<'_, '_, &mut TextFont>,
    ) {
        if let Ok(mut font) = fonts.get_mut(insert.entity) {
            font.font = settings.font_source();
        }
    }

    /// Moves all text to a newly chosen font; other preference changes write nothing.
    fn apply_font(
        settings: Res<'_, Self>,
        mut fonts: Query<'_, '_, &mut TextFont>,
    ) {
        let source = settings.font_source();
        let mut moved = 0;
        for mut font in &mut fonts {
            if font.font != source {
                font.font = source.clone();
                moved += 1;
            }
        }
        if moved > 0 {
            tracing::info!("moved {} text blocks to font {:?}", moved, source);
        }
    }
}

/// Interface text looked up by key in the current language.
#[derive(Clone, Component, Copy, Debug, Eq, PartialEq)]
#[require(Text)]
pub struct LocalizedText(pub &'static str);

impl LocalizedText {
    /// Rewrites labels whose key, language or translations changed; idle frames write nothing.
    fn refresh(
        settings: Res<'_, GameSettings>,
        translations: Res<'_, Translations>,
        mut labels: Query<'_, '_, (Ref<'_, Self>, &mut Text)>,
    ) {
        let relabel = settings.is_changed() || translations.is_changed();
        let locale = settings.locale(&translations);
        for (label, mut text) in &mut labels {
            if relabel || label.is_changed() {
                let shown = translations.text(locale, label.0);
                if text.0 != shown {
                    shown.clone_into(&mut text.0);
                }
            }
        }
    }
}

/// Preferences, the settings screen and the text they shape.
pub struct SettingsUi;

impl Plugin for SettingsUi {
    /// Registers settings input handlers and synchronizes UI state before layout.
    fn build(&self, app: &mut App) {
        app.register_type::<GameSettings>()
            // The renderer sets the adapter's preset; apps without it show high for automatic.
            .init_resource::<AutoProfile>()
            .init_resource::<GameSettings>()
            // Empty until the content pack loads and replaces it, which relabels every text.
            .init_resource::<Translations>()
            .add_observer(GameSettings::adopt_font)
            .add_observer(SettingsPanel::activate)
            .add_observer(SettingsPanel::slide)
            .add_observer(SettingsPanel::click)
            .add_observer(ShaderPanel::activate)
            .add_observer(ShaderPanel::click)
            .add_observer(ShaderPanel::slide)
            .add_systems(
                Update,
                (
                    GameSettings::apply_font
                        .run_if(resource_changed::<GameSettings>),
                    ShaderPanel::describe
                        .run_if(any_with_component::<ShaderPanel>),
                    options::OptionList::bind
                        .run_if(any_with_component::<SettingsPanel>),
                ),
            )
            .add_systems(
                PostUpdate,
                (
                    SettingsPanel::lan_status.run_if(any_with_component::<panel::LanLabel>).run_if(resource_exists::<crate::LanHostStatus>),
                    SettingsPanel::sync
                        .run_if(any_with_component::<controls::SettingControl>),
                    (
                        ShaderPanel::show_tab,
                        ShaderPanel::sync,
                        ShaderPanel::dim_reset,
                    )
                        .run_if(any_with_component::<ShaderPanel>),
                    SettingsPanel::refresh_labels
                        .run_if(any_with_component::<controls::ValueLabel>),
                    // Only when a slider value or a switch state changed, including new ones.
                    skin::Gauge::place_sliders
                        .run_if(any_match_filter::<Changed<SliderValue>>),
                    skin::Gauge::place_knobs
                        .run_if(any_match_filter::<Changed<skin::Skin>>),
                    // Paint after panel sync so new selections show in the same frame.
                    skin::Skin::paint.run_if(any_with_component::<Skin>),
                    LocalizedText::refresh,
                )
                    .chain()
                    .before(bevy::ui::UiSystems::Prepare),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hand-edited values outside the menu's ranges come back to the nearest offered value.
    #[test]
    fn repair_clamps_hand_edited_values() {
        let mut settings = GameSettings::builder()
            .fov(f32::NAN)
            .max_fps(1000)
            .render_distance(64)
            .build();
        settings.repair();
        assert_eq!(settings.fov.to_bits(), 45f32.to_bits());
        assert_eq!(settings.max_fps, 250);
        assert_eq!(settings.render_distance, 16);
        let mut settings = GameSettings::builder()
            .fov(5.)
            .max_fps(0)
            .render_distance(0)
            .build();
        settings.repair();
        assert_eq!(settings.fov.to_bits(), 30f32.to_bits());
        assert_eq!(settings.frame_budget(), None);
        assert_eq!(settings.render_distance, 4);
    }

    /// A language the pack does not offer follows the system instead.
    #[test]
    fn unknown_languages_follow_the_system() {
        let translations = Translations::default();
        let settings = GameSettings::builder().language("xx_yy".into()).build();
        assert_eq!(
            settings.locale(&translations),
            translations.closest(GameSettings::system_locale())
        );
    }
}
