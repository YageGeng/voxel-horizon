//! What each hand holds, as the animations see it: the item's id and its animation
//! category, classified only when the item, knapping or the registries change.

use voxel_assets::ItemRegistry;
use voxel_block::BlockRegistry;
use voxel_inventory::Item;
use voxel_ysm::controller::HandInput;

/// A tool's YSM animation category, by the block tag the tool mines. A new tool class is one
/// row here plus its `hold_*`/`swing:` animations in the pack.
const CATEGORIES: [(&str, &str); 3] = [
    ("horizon:mineable/pickaxe", "pickaxe"),
    ("horizon:mineable/axe", "axe"),
    ("horizon:mineable/shovel", "shovel"),
];

/// The category every knapping hand plays, an extension of YSM's names.
const KNAP: &str = "knap";

/// The content that classifies items, as far as it has loaded.
pub(super) struct Classifier<'a> {
    /// Item definitions.
    pub items: Option<&'a ItemRegistry>,
    /// Block tags.
    pub blocks: Option<&'a BlockRegistry>,
    /// Whether either was reloaded since the last frame, which invalidates every cache.
    pub reloaded: bool,
}

impl Classifier<'_> {
    /// The animation category of `item`: its tool class, if it is a tool of one.
    fn category(&self, item: Item) -> Option<&'static str> {
        let (items, blocks) = (self.items?, self.blocks?);
        let tool = items.get(item)?.tool?;
        let mines = |tag: &str| {
            tag.parse().ok().and_then(|tag| blocks.tag(&tag))
                == Some(tool.blocks)
        };
        CATEGORIES
            .iter()
            .find(|(tag, _)| mines(tag))
            .map(|&(_, category)| category)
    }

    /// The input of a hand holding `item`; knapping plays its own category whatever the
    /// hand holds.
    fn classify(&self, item: Option<Item>, knapping: bool) -> HandInput {
        let name = item
            .zip(self.items)
            .and_then(|(item, items)| items.get(item))
            .map(|def| def.name.to_string());
        let category = if knapping {
            Some(KNAP)
        } else {
            item.and_then(|item| self.category(item))
        };
        HandInput::builder()
            .item(name)
            .category(category.map(str::to_owned))
            .build()
    }
}

/// One hand's input and what it was classified for.
#[derive(Debug, Default)]
struct HeldCache {
    /// The item and knapping it was classified for; `None` before the first frame.
    key: Option<(Option<Item>, bool)>,
    /// The input.
    input: HandInput,
}

impl HeldCache {
    /// The input of a hand holding `item` mid-`stroke`, classified again only when the item,
    /// knapping or the registries changed.
    fn update(
        &mut self,
        classifier: &Classifier<'_>,
        item: Option<Item>,
        knapping: bool,
        stroke: Option<f32>,
    ) -> &HandInput {
        let key = Some((item, knapping));
        if self.key != key || classifier.reloaded {
            self.input = classifier.classify(item, knapping);
            self.key = key;
        }
        self.input.stroke = stroke;
        &self.input
    }
}

/// Both hands' inputs, kept between frames.
#[derive(bevy::prelude::Component, Debug, Default)]
pub(super) struct HeldHands {
    /// The main hand.
    main: HeldCache,
    /// The off hand.
    off: HeldCache,
}

impl HeldHands {
    /// Both hands' inputs this frame from what they hold (`items`, main then off), their
    /// `strokes`, and whether knapping takes them.
    pub(super) fn update(
        &mut self,
        classifier: &Classifier<'_>,
        [main_item, off_item]: [Option<Item>; 2],
        [main_stroke, off_stroke]: [Option<f32>; 2],
        knapping: bool,
    ) -> (&HandInput, &HandInput) {
        (
            self.main
                .update(classifier, main_item, knapping, main_stroke),
            self.off.update(classifier, off_item, knapping, off_stroke),
        )
    }
}
