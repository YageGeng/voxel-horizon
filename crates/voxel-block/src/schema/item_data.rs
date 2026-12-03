//! `data/<ns>/item/*.json`: properties of items that are not blocks.

use serde::Deserialize;

/// An item without a block. Like block data, this engine's own format rejects unknown fields.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ItemDataFile {
    /// Most items one inventory slot holds; tools use 1.
    #[serde(default = "ItemDataFile::full_stack")]
    pub max_stack_size: u8,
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

    /// Missing sizes default to a full stack; typos are rejected like block data.
    #[test]
    fn item_data_defaults_and_rejects_unknown_fields() {
        assert_eq!(ItemDataFile::from_json("{}").unwrap().max_stack_size, 64);
        assert_eq!(
            ItemDataFile::from_json(r#"{"max_stack_size":1}"#)
                .unwrap()
                .max_stack_size,
            1
        );
        let err = ItemDataFile::from_json(r#"{"stack":1}"#).unwrap_err();
        assert!(err.to_string().contains("unknown field"), "{err}");
    }
}
