//! `data/<ns>/block/*.json`: what MC defines in code (properties,
//! collision, render layer).

use std::collections::BTreeMap;

use serde::Deserialize;
use typed_builder::TypedBuilder;

/// Local biome role shared by terrain and item previews. The discriminant is its
/// code in packed paint entries.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum BiomeTint {
    /// Grass, ferns and reeds.
    Grass = 1,
    /// Tree leaves.
    Foliage = 2,
    /// Water surfaces.
    Water = 3,
    /// Grass-tinted soil uses the grass swatch above a fixed soil underside.
    Turf = 5,
}

impl TryFrom<u8> for BiomeTint {
    type Error = u8;

    /// Decode the role packed alongside solid item-plant pigments.
    fn try_from(code: u8) -> Result<Self, Self::Error> {
        match code {
            1 => Ok(Self::Grass),
            2 => Ok(Self::Foliage),
            3 => Ok(Self::Water),
            5 => Ok(Self::Turf),
            _ => Err(code),
        }
    }
}

/// Render layer of a block.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    /// Fully opaque; can hide neighbouring faces.
    #[default]
    Opaque,
    /// Alpha-tested (leaves, plants).
    Cutout,
    /// Alpha-blended (water, glass).
    Translucent,
}

/// Optical medium inside a block's rendered volume.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ViewMedium {
    /// The ordinary atmosphere, including transparent solids such as glass.
    #[default]
    Air,
    /// Water attenuates distant scenery and has a visible exit surface.
    Water,
}

/// Marks a block as a fluid whose `level` property follows the vanilla water levels.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FluidFile {
    /// Animated texture of flowing surfaces in the fluid texture array, twice the block edge
    /// like vanilla's `water_flow`; still textures are used when absent.
    #[serde(default)]
    pub flow_texture: Option<crate::ResourceLocation>,
}

/// Block light a block emits, like vanilla `lightLevel` per state.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum LightEmission {
    /// The same level in every state.
    Uniform(u8),
    /// Levels by variant key, like `{"lit=true": 13}`: a state takes the brightest key it
    /// matches, and states matching none emit nothing.
    ByState(BTreeMap<String, u8>),
}

impl LightEmission {
    /// Whether some state emits light.
    #[must_use]
    pub fn any(&self) -> bool {
        match self {
            Self::Uniform(level) => *level > 0,
            Self::ByState(levels) => levels.values().any(|level| *level > 0),
        }
    }
}

impl Default for LightEmission {
    /// Most blocks emit no light.
    fn default() -> Self {
        Self::Uniform(0)
    }
}

/// One exact pre-break state overrides the ordinary drop. A placeable override
/// also issues the item that restores this state, for example snow-capped leaves.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StateDrop {
    pub when: String,
    pub item: crate::ResourceLocation,
    #[serde(default)]
    pub placeable: bool,
}

/// A `data/<ns>/block/*.json` file: what MC defines in code.
#[derive(Clone, Debug, Deserialize, TypedBuilder)]
#[serde(deny_unknown_fields)]
pub struct BlockDataFile {
    /// Resistance to mining, shared by every state.
    #[serde(default)]
    #[builder(default)]
    pub hardness: crate::Hardness,
    /// Whether the block drops only when mined with a tool made for it, like vanilla
    /// `requiresCorrectToolForDrops`.
    #[serde(default)]
    #[builder(default)]
    pub requires_tool: bool,
    /// Item that mining the block yields when harvested, like coal from coal ore; `None`
    /// yields the block's own item.
    #[serde(default)]
    #[builder(default)]
    pub drop: Option<crate::ResourceLocation>,
    /// A list preserves duplicate selectors for validation instead of silently overwriting them.
    #[serde(default)]
    #[builder(default)]
    pub state_drops: Vec<StateDrop>,
    /// Property name to allowed values; the first value is the default.
    #[serde(default)]
    #[builder(default)]
    pub properties: BTreeMap<String, Vec<String>>,
    /// Fixed sRGB palette indexed by model face tintindex.
    #[serde(default)]
    #[builder(default)]
    pub tints: Vec<[u8; 3]>,
    /// Tinted faces fall back to `tints` in classic mode and without a local palette.
    #[serde(default)]
    #[builder(default)]
    pub biome_tint: Option<BiomeTint>,
    /// Only natural turf tops and leaves opt into local transitions between adjacent columns.
    #[serde(default)]
    #[builder(default)]
    pub biome_blend: bool,
    /// State transitions and movement shapes enabled for this block.
    #[builder(default)]
    pub behaviors: Option<crate::BehaviorFile>,
    /// Whether the block collides with bodies.
    pub solid: bool,
    /// Whether rays (block targeting) stop at the block.
    #[serde(default = "default_true")]
    #[builder(default = true)]
    pub selectable: bool,
    /// Ray-target boxes along each rotated element's longest edge perpendicular to its
    /// rotation axis. 0 or 1 keeps the default of one box per element.
    #[serde(default)]
    #[builder(default)]
    pub selection_slices: u8,
    /// Camera environment inside the rendered block.
    #[serde(default)]
    #[builder(default)]
    pub view_medium: ViewMedium,
    /// Render layer.
    pub render_layer: Layer,
    /// Hide faces between two blocks of this kind.
    #[serde(default)]
    #[builder(default)]
    pub cull_same: bool,
    /// Emitted block-light level, attenuated by one per cell.
    #[serde(default)]
    #[builder(default)]
    pub light_emission: LightEmission,
    /// Linear RGB of the light the block emits, for colored block light; blocks without one
    /// light with the warm default. Only light-emitting blocks may set it.
    #[serde(default)]
    #[builder(default)]
    pub light_color: Option<[f32; 3]>,
    /// Visual drop of an air-exposed translucent cube in sixteenths of a cell (0..=15).
    /// A nonzero value requires each drawn state to have one complete quad per cell side,
    /// with the matching outward cullface on each quad.
    #[serde(default)]
    #[builder(default)]
    pub surface_drop: u8,
    /// Makes the block a fluid that flows and renders by its `level` property.
    #[serde(default)]
    #[builder(default)]
    pub fluid: Option<FluidFile>,
}

impl BlockDataFile {
    /// The slice count of a targetable block that slices its elements; only those need a
    /// separate picking shape and outline.
    pub(crate) fn selection_slices(&self) -> Option<u8> {
        (self.selectable && self.selection_slices > 1)
            .then_some(self.selection_slices)
    }

    /// Camera sampling and lowered surfaces both assume a closed cube per state.
    pub(crate) fn requires_cube(&self) -> bool {
        self.surface_drop > 0 || self.view_medium == ViewMedium::Water
    }
}

/// Blocks are targetable unless a file says otherwise.
const fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FromJson;

    /// Block data rejects typos; a drop names an item.
    #[test]
    fn block_data_rejects_unknown_fields() {
        let e = BlockDataFile::from_json(
            r#"{"solid":true,"render_layer":"opaque","colour":1}"#,
        )
        .unwrap_err();
        assert!(e.to_string().contains("colour"));
        let ok = BlockDataFile::from_json(
            r#"{"solid":false,"render_layer":"cutout"}"#,
        )
        .unwrap();
        assert!(ok.selectable && !ok.cull_same && !ok.requires_tool);
        assert_eq!((ok.drop, ok.biome_tint), (None, None));
        let ore = BlockDataFile::from_json(
            r#"{"solid":true,"render_layer":"opaque","drop":"coal","biome_tint":"foliage"}"#,
        )
        .unwrap();
        assert_eq!(ore.drop.unwrap().to_string(), "horizon:coal");
        assert_eq!(ore.biome_tint, Some(BiomeTint::Foliage));
        assert_eq!(ok.render_layer, crate::Layer::Cutout);
        let lit = BlockDataFile::from_json(
            r#"{"solid":true,"render_layer":"opaque","light_emission":{"lit=true":13}}"#,
        )
        .unwrap();
        assert_eq!(
            lit.light_emission,
            LightEmission::ByState(BTreeMap::from([("lit=true".into(), 13)]))
        );
    }
}
