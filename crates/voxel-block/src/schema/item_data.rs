//! `data/<ns>/item/*.json`: properties of items that are not blocks.

use std::num::NonZeroU16;

use serde::Deserialize;

use crate::ResourceLocation;

/// An item without a block. Like block data, this engine's own format rejects unknown fields.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ItemDataFile {
    /// Most items one inventory slot holds; tools use 1.
    #[serde(default = "ItemDataFile::full_stack")]
    pub max_stack_size: u8,
    /// What the item mines faster and harvests, if it is a tool.
    #[serde(default)]
    pub tool: Option<ToolFile>,
    /// Uses before the item breaks, like vanilla `minecraft:max_damage`; items with it wear
    /// out and cannot stack.
    #[serde(default)]
    pub max_damage: Option<NonZeroU16>,
}

/// A tool's blocks, named by a block tag, and how many times faster than a bare hand it
/// mines them. It harvests every block of the tag except those of its tier's
/// `incorrect_for_drops` tag, like vanilla `ToolMaterial`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToolFile {
    /// Block tag of the blocks the tool is made for, e.g. `horizon:mineable/pickaxe`.
    pub mineable: ResourceLocation,
    /// Mining speed multiplier on those blocks; a finite positive number.
    pub speed: f64,
    /// Block tag of the blocks too hard for the tool's tier, which it still mines at its
    /// speed but never harvests, e.g. `horizon:incorrect_for_wooden_tool`.
    #[serde(default)]
    pub incorrect_for_drops: Option<ResourceLocation>,
}

impl ItemDataFile {
    /// Stack size of ordinary items, matching block items.
    pub const FULL_STACK: u8 = 64;

    /// The data of a block's item: a full stack that is no tool and never wears out.
    pub const BLOCK: Self = Self {
        max_stack_size: Self::FULL_STACK,
        tool: None,
        max_damage: None,
    };

    /// Serde default for [`Self::max_stack_size`].
    const fn full_stack() -> u8 {
        Self::FULL_STACK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FromJson;

    /// Missing sizes default to a full stack and items are not tools; a tool names its tag;
    /// typos are rejected like block data.
    #[test]
    fn item_data_defaults_and_rejects_unknown_fields() {
        let plain = ItemDataFile::from_json("{}").unwrap();
        assert_eq!(plain, ItemDataFile::BLOCK);
        assert_eq!(
            ItemDataFile::from_json(r#"{"max_damage":131}"#)
                .unwrap()
                .max_damage,
            NonZeroU16::new(131)
        );
        let zero = ItemDataFile::from_json(r#"{"max_damage":0}"#).unwrap_err();
        assert!(zero.to_string().contains("nonzero"), "{zero}");
        assert_eq!(
            ItemDataFile::from_json(r#"{"max_stack_size":1}"#)
                .unwrap()
                .max_stack_size,
            1
        );
        let tool = ItemDataFile::from_json(
            r#"{"tool":{"mineable":"mineable/pickaxe","speed":4}}"#,
        )
        .unwrap()
        .tool
        .unwrap();
        assert_eq!(tool.mineable.to_string(), "horizon:mineable/pickaxe");
        assert!((tool.speed - 4.0).abs() < f64::EPSILON);
        let err = ItemDataFile::from_json(r#"{"stack":1}"#).unwrap_err();
        assert!(err.to_string().contains("unknown field"), "{err}");
    }
}
