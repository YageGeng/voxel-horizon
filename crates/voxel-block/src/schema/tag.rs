//! `data/<ns>/tags/{block,item}/*.json`: named sets of blocks or items.

use serde::Deserialize;

/// A `data/<ns>/tags/block/*.json` or `data/<ns>/tags/item/*.json` file.
#[derive(Clone, Debug, Deserialize)]
pub struct TagFile {
    /// Replace entries of lower packs; meaningful once packs stack.
    #[serde(default)]
    pub replace: bool,
    /// Block or item ids and `#tag` references.
    pub values: Vec<TagEntry>,
}

/// One tag entry.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum TagEntry {
    /// A block id or `#tag` reference.
    Id(String),
    /// MC's `{"id": ..., "required": ...}` form; not supported yet.
    Object(serde_json::Value),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FromJson;

    /// Tags accept ids and keep object entries for the error.
    #[test]
    fn tag_entries_parse() {
        let t = TagFile::from_json(
            r##"{"values":["horizon:water","#horizon:plants",
                {"id":"x","required":false}]}"##,
        )
        .unwrap();
        assert!(!t.replace);
        assert!(
            matches!(&t.values[1], TagEntry::Id(s) if s == "#horizon:plants")
        );
        assert!(matches!(t.values[2], TagEntry::Object(_)));
    }
}
