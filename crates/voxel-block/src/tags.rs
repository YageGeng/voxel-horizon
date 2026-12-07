//! Tags: named, nestable sets of blocks or items. Block tags are expanded per state.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use typed_builder::TypedBuilder;

use crate::error::CycleChain;
use crate::{
    BlockDef, BlockId, RegistryError, ResourceLocation, TagEntry, TagFile,
};

/// Index of a block tag in its registry.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TagId(usize);

/// Expanded tags: per tag, a bitset over state ids.
#[derive(Clone, Debug, Default)]
pub(crate) struct TagTable {
    /// Tag id to index.
    ids: HashMap<ResourceLocation, TagId>,
    /// Per tag, bit `s` set when state `s` belongs to it.
    states: Vec<Vec<u64>>,
}

impl TagTable {
    /// Bits per bitset word.
    const WORD: usize = 64;

    /// Spreads each tag's `members`, block indices into `blocks`, over the states of those
    /// blocks, out of `state_count` states in all.
    pub(crate) fn bake(
        members: BTreeMap<ResourceLocation, BTreeSet<u16>>,
        blocks: &[BlockDef],
        state_count: usize,
    ) -> Self {
        let words = state_count.div_ceil(Self::WORD);
        let mut table = Self::default();
        for (index, (id, members)) in members.into_iter().enumerate() {
            let mut bits = vec![0u64; words];
            for def in
                members.iter().filter_map(|b| blocks.get(usize::from(*b)))
            {
                let first = usize::from(def.first_state.0);
                for state in first..first + usize::from(def.state_count) {
                    if let Some(word) = bits.get_mut(state / Self::WORD) {
                        *word |= 1 << (state % Self::WORD);
                    }
                }
            }
            table.ids.insert(id, TagId(index));
            table.states.push(bits);
        }
        table
    }

    /// Index of tag `id`.
    pub(crate) fn tag(&self, id: &ResourceLocation) -> Option<TagId> {
        self.ids.get(id).copied()
    }

    /// Whether `state` belongs to `tag`; unknown states belong to none.
    pub(crate) fn contains(&self, tag: TagId, state: BlockId) -> bool {
        let bit = usize::from(state.0);
        self.states
            .get(tag.0)
            .and_then(|bits| bits.get(bit / TagTable::WORD))
            .is_some_and(|word| (word >> (bit % TagTable::WORD)) & 1 == 1)
    }
}

/// Expands tag files into the members of every tag, like vanilla tag loader. Block tags and
/// item tags share it; members are numbered by `by_name`.
#[derive(TypedBuilder)]
pub struct TagExpander<'a> {
    /// Tag files by id.
    files: &'a BTreeMap<ResourceLocation, TagFile>,
    /// Member id to number: block index or item id.
    by_name: &'a HashMap<ResourceLocation, u16>,
    /// Members of every tag expanded so far.
    #[builder(default)]
    memo: HashMap<&'a ResourceLocation, BTreeSet<u16>>,
    /// Tags being expanded, outermost first, to report cycles.
    #[builder(default)]
    stack: Vec<&'a ResourceLocation>,
}

impl<'a> TagExpander<'a> {
    /// Resolves every tag, nested references included, to its members by tag id.
    ///
    /// # Errors
    /// Tag cycles, entries naming unknown members or tags, malformed ids
    /// and MC's object entries, which are not supported yet.
    pub fn expand(
        mut self,
    ) -> Result<BTreeMap<ResourceLocation, BTreeSet<u16>>, RegistryError> {
        let files = self.files;
        for id in files.keys() {
            self.members(id)?;
        }
        Ok(files
            .keys()
            .map(|id| (id.clone(), self.memo.remove(id).unwrap_or_default()))
            .collect())
    }

    /// Expands tag `id` into `memo`, reporting cycles through `stack`.
    fn members(
        &mut self,
        id: &'a ResourceLocation,
    ) -> Result<(), RegistryError> {
        if self.memo.contains_key(id) {
            return Ok(());
        }
        if let Some(start) = self.stack.iter().position(|seen| *seen == id) {
            let CycleChain(chain) =
                self.stack.iter().skip(start).copied().chain([id]).collect();
            return Err(RegistryError::TagCycle { chain });
        }
        let files = self.files;
        let Some(file) = files.get(id) else {
            return Ok(());
        };
        self.stack.push(id);
        let mut members = BTreeSet::new();
        for entry in &file.values {
            let TagEntry::Id(text) = entry else {
                return Err(RegistryError::UnsupportedFeature {
                    block: id.to_string(),
                    feature: "object tag entries (`{\"id\": ...}`)",
                });
            };
            let parse = |text: &str| {
                text.parse::<ResourceLocation>().map_err(|source| {
                    RegistryError::InvalidId {
                        referrer: id.to_string(),
                        source,
                    }
                })
            };
            let missing = |entry: String| RegistryError::MissingTagEntry {
                tag: id.to_string(),
                entry,
            };
            if let Some(nested) = text.strip_prefix('#') {
                let nested = parse(nested)?;
                let (key, _) = files
                    .get_key_value(&nested)
                    .ok_or_else(|| missing(format!("#{nested}")))?;
                self.members(key)?;
                members
                    .extend(self.memo.get(key).into_iter().flatten().copied());
            } else {
                let member = parse(text)?;
                let index = self
                    .by_name
                    .get(&member)
                    .ok_or_else(|| missing(member.to_string()))?;
                members.insert(*index);
            }
        }
        self.stack.pop();
        self.memo.insert(id, members);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use crate::{
        BlockDataFile, BlockId, BlockRegistry, BlockStateFile, FromJson,
        ModelFile, RegistryBuilder, RegistryError, ResourceLocation, TagFile,
        TextureTable,
    };

    /// Id from `text`.
    fn id(text: &str) -> ResourceLocation {
        text.parse().unwrap()
    }

    /// A registry with `log` (three states) and `stone`, plus `tags`.
    fn build(tags: &[(&str, &str)]) -> Result<BlockRegistry, RegistryError> {
        let state = r#"{"variants":{"":{"model":"block/empty"}}}"#;
        let states = BTreeMap::from([
            (id("log"), BlockStateFile::from_json(state).unwrap()),
            (id("stone"), BlockStateFile::from_json(state).unwrap()),
        ]);
        let data = BTreeMap::from([
            (
                id("log"),
                BlockDataFile::from_json(
                    r#"{"properties":{"axis":["y","x","z"]},"solid":true,"render_layer":"opaque"}"#,
                )
                .unwrap(),
            ),
            (
                id("stone"),
                BlockDataFile::from_json(r#"{"solid":true,"render_layer":"opaque"}"#)
                    .unwrap(),
            ),
        ]);
        let models = HashMap::from([(
            id("block/empty"),
            ModelFile::from_json(r#"{"elements":[]}"#).unwrap(),
        )]);
        let tags: BTreeMap<_, _> = tags
            .iter()
            .map(|(name, src)| (id(name), TagFile::from_json(src).unwrap()))
            .collect();
        RegistryBuilder::builder()
            .states(&states)
            .data(&data)
            .models(&models)
            .textures(&TextureTable::default())
            .tags(&tags)
            .build()
            .build()
    }

    /// Nested tags include every state of every member block.
    #[test]
    fn nested_tag_covers_all_states() {
        let r = build(&[
            ("logs", r#"{"values":["horizon:log"]}"#),
            ("wood", r##"{"values":["#horizon:logs","stone"]}"##),
        ])
        .unwrap();
        let wood = r.tag(&id("wood")).unwrap();
        let logs = r.tag(&id("logs")).unwrap();
        let log = r.default_state(r.block_by_name("log").unwrap());
        for offset in 0..3 {
            let state = BlockId(log.0 + offset);
            assert!(r.has_tag(state, wood) && r.has_tag(state, logs));
        }
        let stone = r.default_state(r.block_by_name("stone").unwrap());
        assert!(r.has_tag(stone, wood));
        assert!(!r.has_tag(stone, logs));
    }

    /// Tag cycles and missing entries are errors.
    #[test]
    fn tag_cycle_and_missing_entry_are_errors() {
        let err = build(&[
            ("a", r##"{"values":["#b"]}"##),
            ("b", r##"{"values":["#a"]}"##),
        ])
        .unwrap_err();
        assert_eq!(
            err,
            RegistryError::TagCycle {
                chain: "horizon:a -> horizon:b -> horizon:a".to_owned()
            }
        );
        for (entry, shown) in
            [("horizon:nope", "horizon:nope"), ("#nope", "#horizon:nope")]
        {
            let err = build(&[("c", &format!(r#"{{"values":["{entry}"]}}"#))])
                .unwrap_err();
            assert_eq!(
                err,
                RegistryError::MissingTagEntry {
                    tag: "horizon:c".to_owned(),
                    entry: shown.to_owned(),
                }
            );
        }
    }

    /// Object entries are reported as unsupported.
    #[test]
    fn object_tag_entry_is_error() {
        let err = build(&[(
            "d",
            r#"{"values":[{"id":"horizon:stone","required":false}]}"#,
        )])
        .unwrap_err();
        assert!(
            matches!(err, RegistryError::UnsupportedFeature { ref block, .. } if block == "horizon:d"),
            "{err}"
        );
    }

    /// Unknown tag ids return None; air is in no tag.
    #[test]
    fn unknown_tag_and_air() {
        let r = build(&[("e", r#"{"values":["stone"]}"#)]).unwrap();
        assert_eq!(r.tag(&id("missing")), None);
        let e = r.tag(&id("e")).unwrap();
        assert!(!r.has_tag(BlockId::AIR, e));
        assert!(!r.has_tag(BlockId(999), e));
    }
}
