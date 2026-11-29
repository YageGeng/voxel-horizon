//! The immutable block registry shared by every engine layer.

use std::collections::HashMap;

use glam::Vec3;
use typed_builder::TypedBuilder;

use crate::{BlockId, BlockState, Face};

/// One block kind and its contiguous range of state ids.
#[derive(Clone, Debug, PartialEq, TypedBuilder)]
pub struct BlockDef {
    /// File stem of the block definition.
    pub name: String,
    /// First state id of the block (its default state).
    pub first_state: BlockId,
    /// Number of states; the product of all property value counts.
    pub state_count: u16,
    /// Properties in key order; the first property varies fastest.
    #[builder(default)]
    pub properties: Vec<(String, Vec<String>)>,
    /// Whether faces between two blocks of this kind are hidden.
    #[builder(default)]
    pub cull_same: bool,
}

impl BlockDef {
    /// Decodes the value index of every property for state offset
    /// `offset`, in property order.
    fn value_indices(&self, offset: usize) -> impl Iterator<Item = usize> {
        let mut rest = offset;
        self.properties.iter().map(move |(_, values)| {
            let len = values.len().max(1);
            let index = rest % len;
            rest /= len;
            index
        })
    }

    /// Offset contribution (stride) of property number `position`.
    fn stride(&self, position: usize) -> usize {
        self.properties
            .iter()
            .take(position)
            .map(|(_, values)| values.len().max(1))
            .product()
    }
}

/// All blocks and baked states; state `0` is air.
#[derive(Clone, Debug)]
pub struct BlockRegistry {
    pub(crate) blocks: Vec<BlockDef>,
    pub(crate) states: Vec<BlockState>,
    pub(crate) by_name: HashMap<String, u16>,
}

impl BlockRegistry {
    /// Baked data of a state; unknown ids resolve to air so that corrupt
    /// data can never index out of bounds.
    #[must_use]
    pub fn state(&self, id: BlockId) -> &BlockState {
        self.states
            .get(usize::from(id.0))
            .or_else(|| self.states.first())
            .unwrap_or(&AIR_STATE)
    }

    /// Block owning a state.
    #[must_use]
    pub fn block_of(&self, id: BlockId) -> &BlockDef {
        self.block(self.state(id).block)
    }

    /// Block by index; unknown indices resolve to air.
    #[must_use]
    pub fn block(&self, index: u16) -> &BlockDef {
        self.blocks
            .get(usize::from(index))
            .or_else(|| self.blocks.first())
            .unwrap_or(&AIR_DEF)
    }

    /// Index of the block named `name`.
    #[must_use]
    pub fn block_by_name(&self, name: &str) -> Option<u16> {
        self.by_name.get(name).copied()
    }

    /// Default (first) state of a block.
    #[must_use]
    pub fn default_state(&self, block: u16) -> BlockId {
        self.block(block).first_state
    }

    /// Total number of states including air.
    #[must_use]
    pub fn state_count(&self) -> usize {
        self.states.len()
    }

    /// Number of blocks including air.
    #[must_use]
    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    /// Whether two states belong to the same block.
    #[must_use]
    pub fn same_block(&self, a: BlockId, b: BlockId) -> bool {
        self.state(a).block == self.state(b).block
    }

    /// Value of property `name` in state `id`.
    #[must_use]
    pub fn property(&self, id: BlockId, name: &str) -> Option<&str> {
        let def = self.block_of(id);
        let offset = usize::from(id.0.checked_sub(def.first_state.0)?);
        def.properties
            .iter()
            .zip(def.value_indices(offset))
            .find(|((prop, _), _)| prop == name)
            .and_then(|((_, values), index)| values.get(index))
            .map(String::as_str)
    }

    /// State equal to `id` except that property `name` is `value`.
    #[must_use]
    pub fn with_property(
        &self,
        id: BlockId,
        name: &str,
        value: &str,
    ) -> Option<BlockId> {
        let def = self.block_of(id);
        let offset = usize::from(id.0.checked_sub(def.first_state.0)?);
        let position = def.properties.iter().position(|(p, _)| p == name)?;
        let (_, values) = def.properties.get(position)?;
        let new_index = values.iter().position(|v| v == value)?;
        let old_index = def.value_indices(offset).nth(position)?;
        let stride = def.stride(position);
        let new_offset = offset - old_index * stride + new_index * stride;
        let new_id = usize::from(def.first_state.0) + new_offset;
        u16::try_from(new_id).ok().map(BlockId)
    }

    /// State to place for `block` when the player clicked a face with
    /// outward normal `hit_normal` while looking along `look`.
    ///
    /// `axis` follows the clicked face, `facing` points back at the
    /// player, `half` is `top` when the underside was clicked; any other
    /// property keeps its default.
    #[must_use]
    pub fn placement_state(
        &self,
        block: u16,
        hit_normal: Face,
        look: Vec3,
    ) -> BlockId {
        let mut id = self.default_state(block);
        let axis = match hit_normal {
            Face::Up | Face::Down => "y",
            Face::North | Face::South => "z",
            Face::East | Face::West => "x",
        };
        let back = -look;
        let facing = if back.x.abs() > back.z.abs() {
            if back.x > 0.0 { "east" } else { "west" }
        } else if back.z > 0.0 {
            "south"
        } else {
            "north"
        };
        let half = if hit_normal == Face::Down {
            "top"
        } else {
            "bottom"
        };
        for (name, value) in
            [("axis", axis), ("facing", facing), ("half", half)]
        {
            id = self.with_property(id, name, value).unwrap_or(id);
        }
        id
    }
}

/// Fallback air state for an (impossible) empty registry.
static AIR_STATE: BlockState = BlockState {
    block: 0,
    faces: Vec::new(),
    occludes: [false; 6],
    collision: Vec::new(),
    selection: Vec::new(),
    layer: crate::Layer::Opaque,
    solid: false,
};

/// Fallback air block for an (impossible) empty registry.
static AIR_DEF: BlockDef = BlockDef {
    name: String::new(),
    first_state: BlockId::AIR,
    state_count: 1,
    properties: Vec::new(),
    cull_same: false,
};
