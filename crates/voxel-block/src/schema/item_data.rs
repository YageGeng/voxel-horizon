//! `data/<ns>/item/*.json`: properties of items that are not blocks.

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
}

/// A tool's blocks, named by a block tag, and how many times faster than a bare hand it
/// mines them. It harvests every block of the tag.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToolFile {
    /// Block tag of the blocks the tool is made for, e.g. `horizon:mineable/pickaxe`.
    pub mineable: ResourceLocation,
    /// Mining speed multiplier on those blocks; a finite positive number.
    pub speed: f64,
}

impl ItemDataFile {
    /// Stack size of ordinary items, matching block items.
    pub const FULL_STACK: u8 = 64;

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
        assert_eq!((plain.max_stack_size, plain.tool), (64, None));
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
