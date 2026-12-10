//! The saved shader preference: the preset the player picked, whether they edited it, and the
//! options they ended up with.

mod panel;
mod present;

use bevy::prelude::*;
use voxel_render::{
    Choices, OptionValue, ShaderOption, ShaderOptions, ShaderProfile,
};

pub(crate) use panel::ShaderPanel;

/// The preset the player picked: automatic, or one of the four fixed presets.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Reflect)]
#[reflect(Default)]
pub enum ShaderPreset {
    /// The preset the adapter suggests.
    #[default]
    Auto,
    /// [`ShaderProfile::Low`].
    Low,
    /// [`ShaderProfile::Medium`].
    Medium,
    /// [`ShaderProfile::High`].
    High,
    /// [`ShaderProfile::Ultra`].
    Ultra,
}

impl Choices for ShaderPreset {
    /// Presets in the order the preset button cycles through them.
    const ALL: &'static [Self] =
        &[Self::Auto, Self::Low, Self::Medium, Self::High, Self::Ultra];
}

impl ShaderPreset {
    /// The fixed preset this one stands for, with automatic resolved to `auto`.
    #[must_use]
    pub const fn profile(self, auto: ShaderProfile) -> ShaderProfile {
        match self {
            Self::Auto => auto,
            Self::Low => ShaderProfile::Low,
            Self::Medium => ShaderProfile::Medium,
            Self::High => ShaderProfile::High,
            Self::Ultra => ShaderProfile::Ultra,
        }
    }

    /// Translation key of this preset's name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Auto => "settings.shader.preset.auto",
            Self::Low => "settings.shader.preset.low",
            Self::Medium => "settings.shader.preset.medium",
            Self::High => "settings.shader.preset.high",
            Self::Ultra => "settings.shader.preset.ultra",
        }
    }
}

impl From<ShaderProfile> for ShaderPreset {
    /// The fixed preset that always renders with `profile`.
    fn from(profile: ShaderProfile) -> Self {
        match profile {
            ShaderProfile::Low => Self::Low,
            ShaderProfile::Medium => Self::Medium,
            ShaderProfile::High => Self::High,
            ShaderProfile::Ultra => Self::Ultra,
        }
    }
}

/// The shader preference saved under `[game.shaders]`. Field names are part of the file
/// format: renaming or removing one resets every player's shader settings, so fields are
/// only ever added.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Default)]
pub struct ShaderSettings {
    /// The preset the options derive from; the base that change marks and reset compare to.
    pub preset: ShaderPreset,
    /// Whether the options differ from the preset's; only then are `options` read back.
    pub custom: bool,
    /// The options in effect, kept equal to the preset's while not custom so the file shows
    /// real values.
    pub options: ShaderOptions,
    /// Whether shaders are on; off renders like the classic game and leaves the preset and
    /// options above untouched for when they come back on.
    pub enabled: bool,
}

impl Default for ShaderSettings {
    /// Shaders on, on the automatic preset; files written before the switch existed keep
    /// their shaders on.
    fn default() -> Self {
        Self {
            preset: ShaderPreset::default(),
            custom: false,
            options: ShaderOptions::default(),
            enabled: true,
        }
    }
}

impl ShaderSettings {
    /// The options of the picked preset, with automatic resolved to `auto`.
    #[must_use]
    pub fn base(&self, auto: ShaderProfile) -> ShaderOptions {
        self.preset.profile(auto).options()
    }

    /// The options to render with.
    #[must_use]
    pub fn effective(&self, auto: ShaderProfile) -> ShaderOptions {
        if self.custom {
            self.options
        } else {
            self.base(auto)
        }
    }

    /// The options to render with: the effective ones while shaders are on, the classic
    /// game's while they are off.
    #[must_use]
    pub fn rendered(&self, auto: ShaderProfile) -> ShaderOptions {
        if self.enabled {
            self.effective(auto)
        } else {
            ShaderOptions::classic()
        }
    }

    /// Sets one option. The result is custom exactly when it differs from the picked preset;
    /// matching another preset does not switch to it.
    pub fn edit(
        &mut self,
        auto: ShaderProfile,
        option: ShaderOption,
        value: OptionValue,
    ) {
        let mut options = self.effective(auto);
        option.set(&mut options, value);
        self.options = options;
        self.custom = options != self.base(auto);
    }

    /// Moves to the next or previous preset, dropping custom edits.
    pub fn cycle(&mut self, auto: ShaderProfile, forward: bool) {
        self.preset = self.preset.step(forward);
        self.reset(auto);
    }

    /// Drops custom edits, restoring the picked preset's options.
    pub fn reset(&mut self, auto: ShaderProfile) {
        self.custom = false;
        self.options = self.base(auto);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_render::{AntiAliasing, ShadowMapSize};

    /// Settings on `preset` with nothing edited.
    fn on(preset: ShaderPreset) -> ShaderSettings {
        ShaderSettings {
            preset,
            custom: false,
            options: ShaderProfile::High.options(),
            enabled: true,
        }
    }

    /// Turning shaders off renders classic and keeps the preset and edits for later.
    #[test]
    fn disabling_shaders_renders_classic_and_keeps_edits() {
        let mut settings = on(ShaderPreset::High);
        settings.edit(
            ShaderProfile::High,
            ShaderOption::Bloom,
            OptionValue::Number(1.0),
        );
        settings.enabled = false;
        assert_eq!(
            settings.rendered(ShaderProfile::High),
            ShaderOptions::classic()
        );
        assert!(settings.custom);
        let bloom = |options: ShaderOptions| options.post.bloom;
        assert!(
            (bloom(settings.effective(ShaderProfile::High)) - 1.0).abs() < 1e-6
        );
        settings.enabled = true;
        assert!(
            (bloom(settings.rendered(ShaderProfile::High)) - 1.0).abs() < 1e-6
        );
        assert!(ShaderSettings::default().enabled);
    }

    /// Editing an option under automatic and reverting it keeps automatic.
    #[test]
    fn editing_then_reverting_keeps_auto() {
        let mut settings = on(ShaderPreset::Auto);
        let aa = ShaderOption::AntiAliasing;
        let msaa = OptionValue::Index(2);
        settings.edit(ShaderProfile::High, aa, msaa);
        assert!(settings.custom);
        assert_eq!(
            settings.effective(ShaderProfile::High).post.anti_aliasing,
            AntiAliasing::Msaa4
        );
        settings.edit(ShaderProfile::High, aa, OptionValue::Index(3));
        assert!(!settings.custom);
        assert_eq!(settings.preset, ShaderPreset::Auto);
    }

    /// An edit that happens to equal another preset stays a custom edit of its own preset.
    #[test]
    fn matching_another_profile_stays_custom() {
        let mut settings = on(ShaderPreset::High);
        // Everything that separates high from ultra.
        for (option, value) in [
            (ShaderOption::LightShafts, OptionValue::Index(3)),
            (ShaderOption::WaterReflections, OptionValue::Index(2)),
            (ShaderOption::Occlusion, OptionValue::Index(2)),
            (ShaderOption::SoftShadows, OptionValue::Index(3)),
            (ShaderOption::ColoredLight, OptionValue::Index(2)),
        ] {
            settings.edit(ShaderProfile::High, option, value);
        }
        assert!(settings.custom);
        assert_eq!(settings.preset, ShaderPreset::High);
        assert_eq!(settings.options, ShaderProfile::Ultra.options());
        assert_eq!(settings.options.shadows.map_size, ShadowMapSize::S2048);
    }

    /// Presets wrap in both directions and cycling drops custom edits.
    #[test]
    fn cycle_walks_presets_both_ways_and_clears_custom() {
        let mut settings = on(ShaderPreset::Ultra);
        settings.cycle(ShaderProfile::Low, true);
        assert_eq!(settings.preset, ShaderPreset::Auto);
        assert_eq!(settings.options, ShaderProfile::Low.options());
        settings.cycle(ShaderProfile::Low, false);
        assert_eq!(settings.preset, ShaderPreset::Ultra);
        settings.edit(
            ShaderProfile::Low,
            ShaderOption::Bloom,
            OptionValue::Number(1.0),
        );
        assert!(settings.custom);
        settings.cycle(ShaderProfile::Low, true);
        assert!(!settings.custom);
        assert_eq!(settings.preset, ShaderPreset::Auto);
    }

    /// Reset drops custom edits and restores the preset's options.
    #[test]
    fn reset_returns_to_the_base_profile() {
        let mut settings = on(ShaderPreset::Medium);
        settings.edit(
            ShaderProfile::High,
            ShaderOption::Bloom,
            OptionValue::Number(1.0),
        );
        settings.reset(ShaderProfile::High);
        assert!(!settings.custom);
        assert_eq!(settings.options, ShaderProfile::Medium.options());
        assert_eq!(
            settings.effective(ShaderProfile::High),
            ShaderProfile::Medium.options()
        );
    }
}
