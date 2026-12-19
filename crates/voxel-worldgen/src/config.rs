//! Worldgen settings loaded from `data/<ns>/worldgen/settings.json`.

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, Error, MapAccess, SeqAccess, Visitor},
};
use serde_json::value::RawValue;
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    fmt,
    ops::{Deref, DerefMut},
};
use typed_builder::TypedBuilder;
use voxel_block::ResourceLocation;
use voxel_chunk::{Chunk, ChunkPos};

use crate::WorldgenError;

/// Selects the terrain algorithm whose output a content pack expects.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum GeneratorVersion {
    /// Bounded uplift, drainage and erosion sampled in unbounded world coordinates.
    #[default]
    Regional,
}

/// Noise parameters and block choices for terrain generation.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct WorldgenConfig {
    /// Terrain algorithm required by this pack.
    #[builder(default)]
    pub generator_version: GeneratorVersion,
    /// World seed.
    pub seed: i32,
    /// Frequency of the large-scale continent noise.
    pub continent_frequency: f32,
    /// Frequency of small surface detail.
    pub detail_frequency: f32,
    /// Frequency of ridged mountain noise.
    pub mountain_frequency: f32,
    /// Frequency of temperature and humidity noise.
    pub biome_frequency: f32,
    /// `(noise, height)` points sorted by noise, linearly interpolated.
    pub height_spline: Vec<[f32; 2]>,
    /// Surface height from which the top block is snow.
    pub snow_line: i32,
    /// Highest water block in an exposed column. Omission keeps the terrain dry
    /// and measures relative heights from `WorldgenConfig::DRY_DATUM` instead.
    #[builder(default, setter(strip_option))]
    pub sea_level: Option<i32>,
    /// Number of soil blocks under the surface block.
    pub dirt_depth: i32,
    /// Frequency of the cave noises.
    pub cave_frequency: f32,
    /// Width of the cave contour band. Zero disables tunnels.
    pub cave_threshold: f32,
    /// Caves stay at least this many blocks below the surface.
    pub cave_min_depth: i32,
    /// Density multiplier for the region’s climate-dependent tree candidates.
    pub tree_chance: f32,
    /// Omit all sites together so minimal packs need no construction materials.
    #[builder(default, setter(strip_option))]
    pub ruins: Option<RuinLayouts>,
    /// Omit the province rules to retain a minimal pack's single stone role.
    #[builder(default, setter(strip_option))]
    pub geology: Option<GeologyConfig>,
    /// Source order is retained until the generator compiles each mineral's draws.
    #[serde(deserialize_with = "WorldgenConfig::deserialize_ores")]
    pub ores: Vec<OreConfig>,
    /// Block names used by the generator.
    pub blocks: WorldgenBlocks,
    /// Grass, foliage and water colors per biome; omission keeps every block's fixed tints.
    #[builder(default, setter(strip_option))]
    pub biome_colors: Option<crate::BiomePalette>,
}

// Keep the pack keys, palette indices and display colors in the same order.
macro_rules! rocks {
    ($($variant:ident => $key:literal, $color:expr),+ $(,)?) => {
        /// Natural rock identities shared by generation, the horizon and the map.
        #[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd)]
        #[repr(u8)]
        pub enum Rock {
            $(#[serde(rename = $key)] $variant),+
        }

        impl Rock {
            /// Stable palette order, independent of the runtime block registry.
            pub const ALL: [Self; 9] = [$(Self::$variant),+];

            /// Return the unqualified material key used by packs and ore hosts.
            pub const fn key(self) -> &'static str {
                match self { $(Self::$variant => $key),+ }
            }

            /// Return the representative rock color under neutral illumination.
            pub const fn srgb(self) -> [u8; 3] {
                match self { $(Self::$variant => $color),+ }
            }
        }

        impl TryFrom<&str> for Rock {
            type Error = ();

            /// Accept only exact rock keys, without namespaces or material suffixes.
            fn try_from(key: &str) -> Result<Self, Self::Error> {
                match key { $($key => Ok(Self::$variant),)+ _ => Err(()) }
            }
        }
    };
}

rocks! {
    Limestone => "limestone", [0xbd, 0xb6, 0x9c],
    Shale => "shale", [0x70, 0x6c, 0x65],
    Sandstone => "sandstone", [0xc6, 0x9c, 0x69],
    Slate => "slate", [0x59, 0x65, 0x72],
    Marble => "marble", [0xda, 0xd6, 0xcd],
    Gneiss => "gneiss", [0x91, 0x87, 0x80],
    Granite => "granite", [0xac, 0x8d, 0x85],
    Basalt => "basalt", [0x46, 0x48, 0x4d],
    Andesite => "andesite", [0x81, 0x87, 0x87],
}

/// World-space dimensions and top-to-bottom sequences for each province type.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct GeologyConfig {
    pub namespace: String,
    pub province_size: i32,
    pub site_jitter: i32,
    pub border_warp: i32,
    pub top_thickness: [i32; 2],
    pub middle_thickness: [i32; 2],
    /// Ore windows use actual ground elevation independently of the rock province.
    pub mountain_above_sea: i32,
    pub mountain: [[Rock; 3]; 2],
    pub craton: [[Rock; 3]; 2],
    pub basin: [[Rock; 3]; 3],
    pub indicators: IndicatorConfig,
}

/// Maximum depth, lateral reach and sampling rates for surface clues.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct IndicatorConfig {
    pub depth: i32,
    pub offset: i32,
    pub one_in: u32,
    pub cap: u32,
    pub loose_one_in: u32,
}

impl GeologyConfig {
    /// Bound the nearest-site search and both layer intervals before sampling any columns.
    pub(crate) fn validate(&self) -> Result<(), WorldgenError> {
        let invalid = |details: &str| WorldgenError::InvalidSettings {
            details: format!("geology.{details}"),
        };
        if self.province_size <= 0 || self.province_size % 2 != 0 {
            return Err(invalid("province_size must be positive and even"));
        }
        if !(0..=self.province_size / 4).contains(&self.site_jitter) {
            return Err(invalid("site_jitter must be in 0..=province_size/4"));
        }
        if !(0..=self.province_size / 8).contains(&self.border_warp) {
            return Err(invalid("border_warp must be in 0..=province_size/8"));
        }
        for (name, [min, max]) in [
            ("top_thickness", self.top_thickness),
            ("middle_thickness", self.middle_thickness),
        ] {
            if min <= 0 || min > max {
                return Err(invalid(&format!(
                    "{name} requires 0 < min <= max"
                )));
            }
        }
        // Widen untrusted inputs before summing even when both ranges are ordered.
        let height = (ChunkPos::MAX_Y - ChunkPos::MIN_Y) * Chunk::SIZE;
        if i64::from(self.top_thickness[1])
            + i64::from(self.middle_thickness[1])
            > i64::from(height)
        {
            return Err(invalid(&format!(
                "top_thickness and geology.middle_thickness together exceed {height} blocks"
            )));
        }
        // Clues must fit the terrain sampler's fixed depth and lateral budgets.
        let clues = &self.indicators;
        if !(1..=32).contains(&clues.depth) {
            return Err(invalid("indicators.depth must be in 1..=32"));
        }
        if !(0..=3).contains(&clues.offset) {
            return Err(invalid("indicators.offset must be in 0..=3"));
        }
        for (field, count) in [
            ("one_in", clues.one_in),
            ("cap", clues.cap),
            ("loose_one_in", clues.loose_one_in),
        ] {
            if count == 0 {
                return Err(invalid(&format!(
                    "indicators.{field} must be positive"
                )));
            }
        }
        Ok(())
    }
}

/// Packs may add any of the new plans to the original cottage and bridgehead.
/// Preserve ordered access while rejecting duplicate names at the JSON boundary.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuinLayouts(BTreeMap<RuinKind, Vec<Vec<String>>>);

impl Deref for RuinLayouts {
    type Target = BTreeMap<RuinKind, Vec<Vec<String>>>;

    /// Expose the ordered plans to the compiler without copying their rows.
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for RuinLayouts {
    /// Keep programmatic edits keyed by the same closed set of layout names.
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<'de> Deserialize<'de> for RuinLayouts {
    /// Check each key before decoding its value so a later plan cannot hide an earlier one.
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct UniqueLayouts;

        impl<'de> Visitor<'de> for UniqueLayouts {
            type Value = RuinLayouts;

            /// Describe the required object when a pack supplies another JSON type.
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map of unique ruin layouts")
            }

            /// Let Serde validate the typed name, then insert each layout exactly once.
            fn visit_map<M: MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut plans = RuinLayouts::default();
                while let Some(kind) = map.next_key::<RuinKind>()? {
                    let Entry::Vacant(entry) = plans.entry(kind) else {
                        return Err(M::Error::duplicate_field(kind.shape().0));
                    };
                    entry.insert(map.next_value()?);
                }
                Ok(plans)
            }
        }

        input.deserialize_map(UniqueLayouts)
    }
}

/// Only these silhouettes have bounded placement rules and validated dimensions.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RuinKind {
    Cottage,
    Bridgehead,
    Watchtower,
    Longhouse,
    Enclosure,
    Well,
    Gateway,
    StandingStones,
    Terrace,
    Chimney,
}

impl WorldgenConfig {
    /// Height datum of a dry pack: 128 blocks above the world floor, the same
    /// clearance revision 13 gave a dry pack's zero datum above its floor at -128.
    pub const DRY_DATUM: i32 = 128;

    /// Absolute height that relative terrain, caves, strata and mountain windows
    /// are measured from: the sea level, or the dry datum when the pack has no sea.
    pub fn datum(&self) -> i32 {
        self.sea_level.unwrap_or(Self::DRY_DATUM)
    }

    /// Buffer one mineral at a time so sibling maps still see every original JSON key.
    fn deserialize_ores<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<OreConfig>, D::Error> {
        struct Minerals;

        impl<'de> Visitor<'de> for Minerals {
            type Value = Vec<OreConfig>;

            /// Identify the setting even if its value is not an array.
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an ores array")
            }

            /// Preserve record indices and names on errors before typed fields exist.
            fn visit_seq<S: SeqAccess<'de>>(
                self,
                mut seq: S,
            ) -> Result<Self::Value, S::Error> {
                let mut ores = Vec::new();
                // Decode each object directly so no intermediate JSON map can hide duplicates.
                while let Some(ore) =
                    seq.next_element::<OreConfig>().map_err(|err| {
                        S::Error::custom(format!("ores[{}].{err}", ores.len()))
                    })?
                {
                    ores.push(ore);
                }
                OreConfig::validate_all(&ores).map_err(S::Error::custom)?;
                Ok(ores)
            }
        }

        d.deserialize_seq(Minerals)
    }

    /// Recheck typed rules after overrides, including packs assembled without JSON.
    pub(crate) fn validate_ores(&self) -> Result<(), WorldgenError> {
        if !self.ores.is_empty() && self.geology.is_none() {
            return Err(WorldgenError::InvalidSettings {
                details: "nonempty ores require geology".into(),
            });
        }
        // Add the settings error prefix here or in the outer JSON loader, never twice.
        OreConfig::validate_all(&self.ores)
            .map_err(|details| WorldgenError::InvalidSettings { details })
    }

    /// Validate the regional sampler directly. Frequencies above one cycle per block alias.
    pub(crate) fn validate_frequencies(&self) -> Result<(), WorldgenError> {
        for (field, value) in [
            ("continent_frequency", self.continent_frequency),
            ("detail_frequency", self.detail_frequency),
            ("mountain_frequency", self.mountain_frequency),
            ("biome_frequency", self.biome_frequency),
            ("cave_frequency", self.cave_frequency),
        ] {
            if !(-1.0..=1.0).contains(&value) {
                return Err(WorldgenError::InvalidFrequency {
                    field,
                    details: format!("expected -1..=1, got {value}"),
                });
            }
        }
        if self.height_spline.is_empty()
            || self.height_spline.iter().flatten().any(|n| !n.is_finite())
            || self
                .height_spline
                .windows(2)
                .any(|pair| matches!(pair, [a, b] if a[0] >= b[0]))
        {
            return Err(WorldgenError::InvalidSettings {
                details: "height spline requires finite points with increasing coordinates".into(),
            });
        }
        Ok(())
    }

    /// Maps continent noise to a base height through `height_spline`.
    #[must_use]
    pub fn spline_height(&self, noise: f32) -> f32 {
        let points = &self.height_spline;
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return 0.0;
        };
        if noise <= first[0] {
            return first[1];
        }
        points
            .windows(2)
            .find_map(|pair| match pair {
                [a, b] if noise <= b[0] => {
                    let t = (noise - a[0]) / (b[0] - a[0]).max(f32::EPSILON);
                    Some(a[1] + (b[1] - a[1]) * t)
                },
                _ => None,
            })
            .unwrap_or(last[1])
    }
}

/// A mineral's independent sampling channel and its mutually exclusive draws.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(try_from = "OreFields")]
pub struct OreConfig {
    pub block: ResourceLocation,
    /// Only the ten clue-bearing metals have a corresponding ground model.
    #[builder(default)]
    pub nugget: Option<ResourceLocation>,
    pub salt: u32,
    pub priority: u8,
    /// Reserved for future packs. No current rule may assign a grade.
    #[builder(default)]
    pub grade: Option<()>,
    pub windows: Vec<OreWindow>,
}

/// Declaration order is the probability interval order, independent of JSON order.
#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd,
)]
#[serde(rename_all = "snake_case")]
pub enum WindowKey {
    Normal,
    Mountain,
    Deep,
}

impl fmt::Display for WindowKey {
    /// Use the pack spelling in diagnostics for programmatically constructed windows.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Normal => "normal",
            Self::Mountain => "mountain",
            Self::Deep => "deep",
        })
    }
}

/// The shape determines how to interpret the vertical dimension and horizontal reach.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Cluster,
    Disc,
    Pipe,
}

/// One draw's host restrictions and inclusive depths below the center column's ground.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(try_from = "OreFields")]
pub struct OreWindow {
    pub key: WindowKey,
    pub hosts: Vec<Rock>,
    pub min_depth: i32,
    pub max_depth: i32,
    pub shape: ShapeKind,
    pub size: i32,
    #[builder(default)]
    pub half_height: Option<i32>,
    #[builder(default)]
    pub thickness: Option<i32>,
    pub density: f64,
    pub rarity: u32,
}

/// Retain all members, including repeated labels, until the whole object is available.
#[derive(Default)]
struct OreFields(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for OreFields {
    /// Visit every member before converting an ore or window into typed fields.
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_map(Self::default())
    }
}

impl<'de> Visitor<'de> for OreFields {
    type Value = Self;

    /// Describe the required input when a pack supplies a scalar or an array.
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an ore or window object")
    }

    /// Preserve member order and defer numeric parsing until a field path is available.
    fn visit_map<M: MapAccess<'de>>(
        mut self,
        mut map: M,
    ) -> Result<Self, M::Error> {
        while let Some(member) = map.next_entry()? {
            self.0.push(member);
        }
        Ok(self)
    }
}

impl OreFields {
    /// Report duplicates before validating values, with the same label as other field errors.
    fn named<T>(
        mut self,
        label: &str,
        decode: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        // A valid name may follow the offending field or even an invalid copy of the label.
        let name = self
            .0
            .iter()
            .filter(|(key, _)| key == label)
            .find_map(|(_, raw)| String::deserialize(raw.as_ref()).ok());
        let invalid =
            |err: String| format!("{err} ({})", name.as_deref().unwrap_or("?"));
        let mut seen = BTreeSet::new();
        for (field, _) in &self.0 {
            if !seen.insert(field) {
                return Err(invalid(format!("{field}: duplicate field")));
            }
        }
        let value = decode(&mut self).map_err(invalid)?;
        // A present field must be consumed, even if its JSON value was null.
        if let Some((field, _)) = self.0.first() {
            return Err(invalid(format!("{field} is not allowed here")));
        }
        Ok(value)
    }

    /// Only omission is optional. A present key must decode to its exact field type.
    fn optional<T: DeserializeOwned>(
        &mut self,
        field: &str,
    ) -> Result<Option<T>, String> {
        let Some(index) = self.0.iter().position(|(key, _)| key == field)
        else {
            return Ok(None);
        };
        // Duplicate checks are complete, so removing a member need not preserve object order.
        let (_, raw) = self.0.swap_remove(index);
        T::deserialize(raw.as_ref())
            .map(Some)
            .map_err(|err| format!("{field}: {err} in field value"))
    }

    /// Decode a required value with the field name attached to any Serde error.
    fn take<T: DeserializeOwned>(&mut self, field: &str) -> Result<T, String> {
        self.optional(field)?
            .ok_or_else(|| format!("{field} is required"))
    }
}

impl TryFrom<OreFields> for OreConfig {
    type Error = String;

    /// Name retired cave fields before reporting the missing replacement windows.
    fn try_from(fields: OreFields) -> Result<Self, Self::Error> {
        fields.named("block", |fields| {
            if let Some((old, _)) = fields.0.iter().find(|(key, _)| {
                matches!(key.as_str(), "min_y" | "max_y" | "chance")
            }) {
                return Err(format!("{old} is obsolete, use windows"));
            }
            // Serde's unit type accepts only JSON null for the reserved grade.
            fields.optional::<()>("grade").map_err(|err| {
                format!("{err} (grade must be null or omitted)")
            })?;
            // Keep window objects intact until their source index is known.
            let raw: Vec<Box<RawValue>> = fields.take("windows")?;
            let mut windows = Vec::with_capacity(raw.len());
            for (index, window) in raw.into_iter().enumerate() {
                let parsed = OreWindow::deserialize(window.as_ref())
                    .map_err(|err| format!("windows[{index}].{err}"))?;
                windows.push(parsed);
            }
            Ok(Self::builder()
                .block(fields.take("block")?)
                .nugget(fields.optional("nugget")?)
                .salt(fields.take("salt")?)
                .priority(fields.take("priority")?)
                .windows(windows)
                .build())
        })
    }
}

impl TryFrom<OreFields> for OreWindow {
    type Error = String;

    /// Require integer dimensions when present and report an extraneous key before a missing one.
    fn try_from(fields: OreFields) -> Result<Self, Self::Error> {
        fields.named("key", |fields| {
            let window = Self::builder()
                .key(fields.take("key")?)
                .hosts(fields.take("hosts")?)
                .min_depth(fields.take("min_depth")?)
                .max_depth(fields.take("max_depth")?)
                .shape(fields.take("shape")?)
                .size(fields.take("size")?)
                .half_height(fields.optional("half_height")?)
                .thickness(fields.optional("thickness")?)
                .density(fields.take("density")?)
                .rarity(fields.take("rarity")?)
                .build();
            window.validate_dimensions()?;
            Ok(window)
        })
    }
}

impl OreConfig {
    /// Bind clues by mineral identity in the block's own namespace, never by salt or array index.
    fn validate_nugget(&self) -> Result<(), &'static str> {
        match self.block.path().strip_prefix("ore_") {
            Some(
                metal @ ("native_copper" | "malachite" | "cassiterite"
                | "bismuthinite" | "sphalerite" | "native_gold"
                | "native_silver" | "hematite" | "magnetite"
                | "limonite"),
            ) => {
                if !self.nugget.as_ref().is_some_and(|name| {
                    name.namespace() == self.block.namespace()
                        && name.path() == format!("ground_{metal}_nugget")
                }) {
                    return Err(
                        "nugget must name the matching metal's ground nugget",
                    );
                }
            },
            _ if self.nugget.is_some() => {
                return Err("nugget is only allowed on clue-bearing metals");
            },
            _ => {},
        }
        Ok(())
    }

    /// Check catalog-wide identities and the probability budget shared by each mineral's windows.
    fn validate_all(ores: &[Self]) -> Result<(), String> {
        let mut blocks = BTreeSet::new();
        let mut salts = BTreeSet::new();
        for (index, ore) in ores.iter().enumerate() {
            let invalid = |reason: &str| {
                format!("ores[{index}].{reason} ({})", ore.block)
            };
            if !blocks.insert(&ore.block) {
                return Err(invalid("block must be unique"));
            }
            if !salts.insert(ore.salt) {
                return Err(invalid("salt must be unique"));
            }
            if ore.grade.is_some() {
                return Err(invalid("grade must be absent"));
            }
            if !(1..=4).contains(&ore.priority) {
                return Err(invalid("priority must be in 1..=4"));
            }
            if !(1..=3).contains(&ore.windows.len()) {
                return Err(invalid("windows must contain 1..=3 entries"));
            }
            ore.validate_nugget().map_err(invalid)?;
            let mut keys = BTreeSet::new();
            let mut probability = 0.;
            for (i, window) in ore.windows.iter().enumerate() {
                let failure = |reason: &str| {
                    invalid(&format!("windows[{i}].{reason} ({})", window.key))
                };
                if !keys.insert(window.key) {
                    return Err(failure("key must be unique"));
                }
                window.validate(ore.nugget.is_some()).map_err(failure)?;
                probability += 1. / f64::from(window.rarity);
                if probability > 1. {
                    return Err(failure("rarity probabilities exceed one"));
                }
            }
        }
        Ok(())
    }
}

impl OreWindow {
    /// Include the pipe axis drift without overflowing on untrusted radii.
    #[must_use]
    pub fn reach(&self) -> i32 {
        match self.shape {
            ShapeKind::Pipe => self.size.saturating_add(6),
            ShapeKind::Cluster | ShapeKind::Disc => self.size,
        }
    }

    /// Bound all geometry and draw inputs before a worker can sample a candidate.
    fn validate(&self, has_nugget: bool) -> Result<(), &'static str> {
        let mut hosts = BTreeSet::new();
        if self.hosts.is_empty()
            || self.hosts.iter().any(|rock| !hosts.insert(rock))
        {
            return Err("hosts must be nonempty and distinct");
        }
        // Revision 14 halves the depth bands: deep windows start below 60 blocks.
        if self.min_depth < 0
            || (self.key == WindowKey::Deep && self.min_depth < 61)
        {
            return Err(
                "min_depth must be nonnegative and at least 61 for deep windows",
            );
        }
        let height = (ChunkPos::MAX_Y - ChunkPos::MIN_Y) * Chunk::SIZE;
        if self.max_depth < self.min_depth || self.max_depth >= height {
            return Err(
                "max_depth must be at least min_depth and below the world height",
            );
        }
        let max_reach = if has_nugget { 14 } else { 32 };
        if self.size <= 0 || self.reach() > max_reach {
            return Err(
                "size must be positive and fit the horizontal probe budget",
            );
        }
        if !(self.density > 0. && self.density <= 1.) {
            return Err("density must be finite and in (0, 1]");
        }
        if self.rarity == 0 {
            return Err("rarity must be positive");
        }
        self.validate_dimensions()
    }

    /// Discs use total thickness, while clusters and pipes extend by a half-height on each side.
    fn validate_dimensions(&self) -> Result<(), &'static str> {
        match self.shape {
            ShapeKind::Disc => {
                if self.half_height.is_some() {
                    return Err("half_height is invalid for discs");
                }
                if !matches!(self.thickness, Some(1..=8)) {
                    return Err("thickness must be in 1..=8");
                }
            },
            ShapeKind::Cluster | ShapeKind::Pipe => {
                if self.thickness.is_some() {
                    return Err("thickness is only valid for discs");
                }
                if !matches!(self.half_height, Some(1..=64)) {
                    return Err("half_height must be in 1..=64");
                }
            },
        }
        Ok(())
    }
}

/// One fixed material and its vertical thickness in the repeating canyon sequence.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Stratum {
    pub block: ResourceLocation,
    pub thickness: std::num::NonZeroU8,
}

/// Independent inventory and terrain identities for a species.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TreeBlocks {
    pub log: ResourceLocation,
    pub leaves: ResourceLocation,
}

/// Block ids for each terrain role.
#[derive(Clone, Debug, Deserialize, PartialEq, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct WorldgenBlocks {
    /// Plains surface.
    pub grass: ResourceLocation,
    /// Species variants on the optional ground-cover block.
    #[builder(default)]
    pub flora: Option<ResourceLocation>,
    /// Soil under grass.
    pub dirt: ResourceLocation,
    /// Bedrock-free underground filler.
    pub stone: ResourceLocation,
    /// Bottom-to-top bands. Minimal packs can omit them and keep ordinary stone.
    #[serde(default)]
    #[builder(default)]
    pub strata: Vec<Stratum>,
    /// Desert surface and soil.
    pub sand: ResourceLocation,
    /// Surface at or above the snow line.
    pub snow: ResourceLocation,
    /// Optional solid glacial material. Minimal packs can reuse snow.
    #[builder(default)]
    pub ice: Option<ResourceLocation>,
    /// Each species needs a distinct trunk and leaf block whenever trees are enabled.
    #[builder(default)]
    #[serde(default)]
    pub woodland: std::collections::BTreeMap<String, TreeBlocks>,
    /// Block for still water, required when a sea level is configured.
    #[builder(default, setter(strip_option))]
    pub water: Option<ResourceLocation>,
}

#[cfg(test)]
mod tests {
    use super::WorldgenConfig;
    use voxel_block::FromJson;

    /// Excessive spatial frequencies must name the offending pack setting.
    #[test]
    fn unsafe_frequencies_identify_the_pack_field() {
        let pack: serde_json::Value = serde_json::from_str(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        for (field, frequency) in [
            ("continent_frequency", 1.01),
            ("continent_frequency", -1.1),
            ("detail_frequency", 1.45),
            ("mountain_frequency", 1.73),
            ("biome_frequency", -1.29),
            ("cave_frequency", 1.76),
        ] {
            let mut pack = pack.clone();
            pack[field] = frequency.into();
            let config =
                serde_json::from_value::<WorldgenConfig>(pack).unwrap();
            let err = config.validate_frequencies().expect_err(field);
            assert!(err.to_string().contains(field), "{err}");
        }
    }

    /// Programmatic callers may supply non-finite numbers even though JSON cannot encode them.
    #[test]
    fn nonfinite_frequencies_are_rejected() {
        let mut config = WorldgenConfig::from_json(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        for frequency in [f32::NAN, f32::NEG_INFINITY, f32::INFINITY] {
            config.cave_frequency = frequency;
            let err = config.validate_frequencies().unwrap_err();
            assert!(err.to_string().contains("cave_frequency"), "{err}");
        }
    }

    /// Reject retired terrain fields and require the generator selected by the pack.
    #[test]
    fn generation_version_is_checked_on_load() {
        let mut pack: serde_json::Value = serde_json::from_str(include_str!(
            "../../../assets/content/data/horizon/worldgen/settings.json"
        ))
        .unwrap();
        let mut obsolete = pack.clone();
        obsolete["blocks"]["pickups"] =
            serde_json::json!(["rock", "fallen_branch"]);
        assert!(
            serde_json::from_value::<WorldgenConfig>(obsolete)
                .unwrap_err()
                .to_string()
                .contains("pickups")
        );
        pack.as_object_mut().unwrap().remove("generator_version");
        assert!(
            serde_json::from_value::<WorldgenConfig>(pack.clone())
                .unwrap_err()
                .to_string()
                .contains("generator_version")
        );
        for version in ["v1", "v2", "v3", "veloren"] {
            pack["generator_version"] = version.into();
            let err = serde_json::from_value::<WorldgenConfig>(pack.clone())
                .unwrap_err();
            assert!(err.to_string().contains(version), "{err}");
        }
    }
}
